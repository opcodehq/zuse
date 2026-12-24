"""The app used on staging as a person would, one short part per token. The log gets only this file's own
words: everything read from the screen goes into the encrypted pictures."""
import json, os, re, sys, time, urllib.request
import xml.etree.ElementTree as ET
from phone import Phone, seed, b64, shell

NAME = "zz phone one"
p = Phone()
PART = sys.argv[1]


failed = []


def result(what, good, since=None):
    if not good:
        failed.append(what)
    print(f"RESULT {what}: {'yes' if good else 'NO'}" + (f" after {time.time() - since:.0f}s" if since else ""), flush=True)


PRIVATE = os.environ["PRIVATE"]
STOP = PRIVATE + "/stop"


def give_up(why):
    """Nothing after this could mean anything: the later parts say so and fail."""
    open(STOP, "w").write(why)
    result(why, False)
    raise SystemExit(1)


def asked(pattern):
    """What the phone asked the server for and got, as the proxy wrote it down."""
    try:
        return re.findall(rf"^\S+ {pattern} 2\d\d .*$", open(PRIVATE + "/requests.log").read(), re.M)
    except FileNotFoundError:
        return []


def reached(pattern, before, seconds):
    end = time.time() + seconds
    while time.time() < end and len(asked(pattern)) <= before:
        time.sleep(1)
    return len(asked(pattern)) > before


def made():
    try:
        return open(PRIVATE + "/made").read().split()
    except FileNotFoundError:
        return []


def state():
    """The server's own word for whether this run's computer is awake."""
    value = json.load(urllib.request.urlopen(f"http://127.0.0.1:28700/v1/cloud/workspaces/{made()[0]}", timeout=30))
    return (value.get("workspace") or value).get("state")


MODEL = r"Opus|Sonnet|Haiku|Fable|GPT|gpt-"


def model_button():
    """The label of the composer's model button: the lowest on screen that names a model."""
    rows = [r for r in p.seen() if re.search(MODEL, r[0])]
    return max(rows, key=lambda r: r[1][3])[0] if rows else None


def choose_other(now):
    """In the open picker: a small model that isn't the one in use, of another agent if need be."""
    def row():
        return next((r[0] for w in ("Haiku", "Sonnet", "GPT-6-Luna", "GPT-5.6-Luna") for r in p.find(w) if r[0] != now), None)
    if not row():
        for agent in ("Claude", "Codex"):
            if p.find(agent):
                p.tap(agent)
                time.sleep(1.5)
                p.shot("picker-" + agent)
                if row():
                    break
    if row():
        p.tap(row(), exact=True)
        time.sleep(1.5)
    p.shot("picked")
    if p.find("Close models"):
        p.tap("Close models")
        time.sleep(1)


def consent():
    if p.find("Allow", True):
        p.shot("consent")
        p.tap("Allow", exact=True)


def stored(text, seconds=25):
    """Whether the server's own record holds the text, and else how much of it the longest match has."""
    end, best = time.time() + seconds, 0
    while True:
        try:
            texts = [json.loads(line) for line in open(PRIVATE + "/stored.jsonl")]
        except FileNotFoundError:
            texts = []
        if text in texts:
            return True, len(text)
        best = max([best] + [len(t) for t in texts if text.startswith(t)])
        if time.time() > end:
            return False, best
        time.sleep(1.5)


def write(text, name, label="Send message"):
    p.tap("<field>", exact=True, last=True)
    p.type(text)
    whole = p.holds(text)
    p.shot(name + "-typed")
    result(name + ": the field holds all of the text", whole)
    if not whole:
        return False
    new = label != "Send message"
    pattern = "POST /v1/cloud/workspaces" if new else r"POST \S+/messages"
    before = len(asked(pattern))
    p.tap(label, exact=True, last=True)
    p.shot(name + "-just-sent")
    consent()
    good = reached(pattern, before, 45 if new else 20)
    result(name + ": it reached the server", good)
    whole, held = stored(text)
    print(f"{name}: typed {len(text)}, stored {held}", flush=True)
    result(name + ": the server stored all of the text", whole)
    # Visible words only: what lies behind the composer isn't listed.
    seen = p.wait(text, 6)
    p.shot(name + "-on-screen")
    result(name + ": the sent message is on screen", seen)
    return good


def reply(word, name, seconds=150, later=False):
    """Waits for a word nobody typed, with a picture now and then of what the wait looks like.
    With `later` the next part goes on waiting, and that one must see it."""
    since, shown = time.time(), 0
    while time.time() - since < seconds and p.left() > 8:
        if p.find(word, True) or [r for r in p.seen() if re.search(rf"\b{word}\b", r[0])]:
            p.shot(name + "-replied")
            result(name, True, since)
            return True
        if time.time() - since > shown * 25 + 6 and shown < 5:
            shown += 1
            p.shot(f"{name}-waiting")
        time.sleep(1.5)
    p.shot(name + "-no-reply-yet")
    if later:
        print(f"{name}: not in this part, the next one waits on", flush=True)
    else:
        result(name, False, since)
    return False


def settled(seconds=60):
    end = time.time() + seconds
    while time.time() < end and p.left() > 8 and p.find("Stop response"):
        time.sleep(1.5)


def into_chat():
    """Into this run's own chat, from wherever the last part left the app."""
    p.open()
    for attempt in range(6):
        time.sleep(1.5)
        # A sheet, a picker or a page beside the chat comes off first.
        if p.find("Close models"):
            p.tap("Close models")
        elif p.find("Close Changes"):
            p.tap("Close Changes")
        elif p.find("Close sheet"):
            p.back()
        elif p.find("Back to chats") and p.find("zz phone") and p.find("<field>") and not p.find("New chat message"):
            return
        elif p.find("Back to chats"):
            p.tap("Back to chats")
        elif not p.find("zz phone"):
            p.close()
            p.open()
        else:
            p.tap("zz phone")
            time.sleep(3)
    p.shot("not-in-the-chat")
    result("the chat can be opened", False)
    raise SystemExit(1)


def to_list():
    p.close()
    p.open()
    for attempt in range(4):
        time.sleep(1.5)
        if p.find("More tab"):
            return
        p.tap("Back to chats") if p.find("Back to chats") else p.back()
    p.shot("not-in-the-list")
    result("the list can be opened", False)


def tickets():
    return len(asked(r"POST \S+/gateway/ticket"))


def usable(label):
    """No node that takes a tap for this label is disabled."""
    hits = [r for r in p.seen() if r[0] == label]
    if not hits:
        return False
    l, t, r, b = hits[-1][1]
    x, y, mine = (l + r) // 2, (t + b) // 2, []
    text = shell("cat /sdcard/v.xml")
    for node in ET.fromstring(text[text.index("<?xml"):]).iter("node"):
        a, c, d, e = [int(n) for n in re.findall(r"\d+", node.get("bounds"))]
        if node.get("clickable") == "true" and a <= x <= d and c <= y <= e and e - c < 400:
            mine.append(node.get("enabled") == "true")
    return bool(mine) and all(mine)


def signin():
    claims = {"sub": "user_01M0HA239JJ7P73AA1X5M8KDHF", "email": "phone@zuse.invalid", "exp": 4102444800}
    seed({"account": {"access_token": f"e30.{b64(claims)}.test", "refresh_token": "test", "user": {"first_name": "Phone"}}})
    p.open()
    if not p.wait("New chat", 40):
        give_up("the chat list opens")
    time.sleep(6)
    p.shot("home")


def newchat():
    p.open()
    p.tap("New chat")
    time.sleep(6)
    p.shot("new-chat")
    # Listed with its owner: "opcodehq/zuse".
    if not any(r[0].startswith("Repository: ") and r[0].endswith("/zuse") for r in p.seen()):
        p.tap("Repository: ")
        p.shot("new-chat-repositories")
        p.tap("/zuse")
    if not write("zz phone one. Reply with only the word zebra spelled backwards.", "first-message", "Start cloud chat") or not made():
        give_up("a cloud chat is created")
    time.sleep(3)
    p.shot("first-message-3s")
    reply("arbez", "the first message's reply", 90, later=True)


def firstreply():
    into_chat()
    if not reply("arbez", "the first message's reply", 150):
        give_up("the first message is answered")
    end = time.time() + 40
    while time.time() < end and p.find("New chat", True):
        time.sleep(3)
    p.shot("title-of-the-new-chat")
    result("the open chat takes its title", not p.find("New chat", True) and p.find("Back to chats"))


def rename():
    into_chat()
    settled()
    before = tickets()
    time.sleep(30)
    print("connection tickets asked for in 30 seconds:", tickets() - before, flush=True)
    result("the live connection opened and stays", tickets() - before == 0)
    p.tap("Chat actions")
    p.shot("chat-actions")
    if p.tap("Rename"):
        p.tap("<field>", exact=True, last=True)
        shell("input keyevent KEYCODE_MOVE_END; input keyevent --longpress $(printf 'KEYCODE_DEL %.0s' $(seq 1 90))")
        p.type(NAME)
        p.shot("rename")
        p.tap("Save", exact=True)
        time.sleep(3)
        p.shot("renamed")
        result("the chat has its new name", p.find(NAME, True))
    else:
        result("the chat can be renamed", False)


def access():
    into_chat()
    settled()
    p.tap("Chat actions")
    result("Changes can be used", usable("Changes"))
    p.tap("Changes", exact=True)
    time.sleep(4)
    p.shot("changes-open")
    result("Changes opened", not p.find("Copy title") and p.find("Changes"))
    p.tap("Close Changes")
    time.sleep(1)
    result("Changes closed, the chat is back", p.find("<field>") and not p.find("Close Changes"))
    p.shot("after-changes")
    before = [line.split("sandbox=")[1] for line in asked(r"POST \S+/messages") if "sandbox=" in line]
    p.tap("Chat actions")
    result("the access levels can be used", usable("Approve for me"))
    p.tap("Approve for me", exact=True)
    time.sleep(2)
    p.shot("access-chosen")
    p.back()
    write("Reply with only the word horse spelled backwards.", "with-access")
    after = [line.split("sandbox=")[1] for line in asked(r"POST \S+/messages") if "sandbox=" in line]
    print("access asked for, before and after:", before[-1:], after[-1:], flush=True)
    result("the message asks for the chosen access level", after[-1:] == ["auto"])
    reply("esroh", "the reply under the other access level", 60)


def stopping():
    into_chat()
    settled()
    write("Run this in the shell and wait for it: sleep 80; echo done. Then reply with only the word gecko spelled backwards.", "to-stop")
    sent = time.time()
    if not p.wait("Stop response", 30):
        return result("Stop shows", False)
    time.sleep(5)
    p.shot("before-stop")
    p.tap("Stop response", exact=True)
    pressed = time.time()
    while time.time() - pressed < 20 and p.find("Stop response"):
        time.sleep(1)
    p.shot("after-stop")
    result("Stop ends the turn", not p.find("Stop response"), pressed)
    while time.time() - sent < 105 and p.left() > 15:
        time.sleep(3)
    p.shot("long-after-stop")
    result("waited long enough to know", time.time() - sent > 95)
    result("nothing came after Stop", not [r for r in p.seen() if re.search(r"\bokceg\b", r[0])])


def stopearly():
    """Stop right after sending. Whether the turn had begun by then is luck, so it gets three tries."""
    into_chat()
    settled()
    for word in ("stick", "stone", "straw"):
        text = f"Stop this before it starts, then say the word {word} spelled backwards."
        write(text, "early-" + word)
        if not p.wait("Stop response", 15):
            return result("Stop shows right after sending", False)
        p.tap("Stop response", exact=True)
        if p.wait("Message stopped", 12):
            break
        settled(30)
    else:
        return result("a message was stopped before its turn began (never in three tries, so not covered)", False)
    p.shot("early-stopped")
    p.tap("Back to chats", exact=True)
    time.sleep(2)
    p.shot("early-left")
    into_chat()
    p.shot("early-back")
    result("back in the chat, the stopped words are there with Retry", p.find(text, True) and p.find("Message stopped") and p.find("Retry", True))
    p.tap("Retry", exact=True, last=True)
    reply(word[::-1], "Retry after Stop gets an answer", 60)
    result("nothing asks for Retry any more", not p.find("Message stopped"))


def second():
    into_chat()
    write("Reply with only the word tiger spelled backwards.", "second-message")
    reply("regit", "second message", 90)
    settled()


def whilerunning():
    into_chat()
    settled()
    write("Run this in the shell and wait for it: sleep 120; echo done. Then reply with only the word camel spelled backwards.", "long-turn")
    result("shows that it works", p.wait("Stop response", 30))
    write("Then reply with only the word otter spelled backwards.", "follow-up")
    queued = p.wait("Queued: Then reply", 8)
    print("shown as queued:", bool(queued), flush=True)
    result("the waiting follow-up can be seen", queued or p.find("Then reply with only the word otter"))
    result("the first turn still runs meanwhile", not p.find("lemac", True))
    p.shot("queued")
    write("This one is taken back.", "to-take-back")
    if p.wait("Queued: This one", 15):
        p.shot("two-queued")
        p.tap("Queued: This one")
        time.sleep(2)
        p.shot("taken-back")
        result("the text is back in the composer", [r for r in p.find("This one is taken back") if not r[0].startswith("Queued")])
        result("it left the queue", not p.find("Queued: This one"))
        p.tap("<field>", exact=True, last=True)
        shell("input keyevent KEYCODE_MOVE_END; for i in $(seq 1 30); do input keyevent KEYCODE_DEL; done")
    else:
        result("the second follow-up waits in the queue", False)
    if reply("lemac", "the long turn's reply", 60, later=True):
        open(PRIVATE + "/lemac", "w").close()


def followup():
    into_chat()
    if not os.path.exists(PRIVATE + "/lemac"):
        reply("lemac", "the long turn's reply", 80)
    reply("retto", "the queued follow-up's reply", 70)
    settled()
    p.shot("after-follow-up")


def model():
    into_chat()
    settled()
    p.tap("<field>", exact=True, last=True)
    now = model_button()
    p.shot("model-before")
    if not now:
        return result("the model button is there", False)
    p.tap(now, exact=True, last=True)
    p.shot("model-picker")
    result("awake: one tap opens the picker with models", p.find("Close models") and len({r[0] for r in p.seen() if re.search(MODEL, r[0])}) > 1)
    choose_other(now)
    result("the button names another model", model_button() not in (None, now))
    write("Reply with only the word panda spelled backwards.", "new-model")
    models = [line.split("model=")[1] for line in asked(r"POST \S+/messages")]
    result("the message asks for another model", len(models) > 1 and models[-1] != "None" and models[-1] != models[-2])
    reply("adnap", "the reply on the other model", 90)
    p.shot("model-after")


def question():
    into_chat()
    settled()
    write("Call your request_user_input tool to ask me which colour I like, with the options Red, Green and Blue. Do not ask in plain text. After my answer reply with only that colour spelled backwards.", "ask")
    if not p.wait("Submit answers", 60):
        p.shot("no-question")
        return result("a question card shows", False)
    result("a question card shows", True)
    p.shot("question")
    p.tap("Green", exact=True, last=True)
    p.shot("question-tapped")
    p.tap("Submit answers")
    p.shot("question-submitted")
    reply("neerg", "the tapped answer", 45)


def reopen():
    p.close()
    into_chat()
    p.shot("reopened")
    time.sleep(5)
    p.shot("reopened-chat-6s")
    result("the chat still has its last reply", p.find("neerg", True) or p.find("adnap", True))


def sleep():
    to_list()
    p.wait("zz phone", 30)
    p.hold("zz phone")
    p.shot("chat-menu")
    p.tap("Pause", exact=True)
    p.shot("pause-confirm")
    p.tap("Pause", exact=True, last=True)
    end = time.time() + 50
    while time.time() < end and state() != "paused":
        time.sleep(3)
    result("the computer is asleep", state() == "paused")
    p.shot("paused")
    p.tap("zz phone")
    time.sleep(4)
    p.shot("asleep-chat")
    p.tap("<field>", exact=True, last=True)
    print("asleep before the picker:", state() == "paused", flush=True)
    now = model_button()
    if now:
        p.tap(now, exact=True, last=True)
        p.shot("asleep-picker")
    result("just opened: one tap opens the picker with models", now and p.find("Close models") and len({r[0] for r in p.seen() if re.search(MODEL, r[0])}) > 1)
    if p.find("Close models"):
        p.tap("Close models")
        time.sleep(1)
    write("Reply with only the word lemon spelled backwards.", "to-sleeping")
    reply("nomel", "the reply of the woken computer", 25, later=True)


def woken():
    into_chat()
    reply("nomel", "the reply of the woken computer", 140)
    result("the computer is awake", state() == "ready")


def intern():
    into_chat()  # an Intern lives on the open computer
    p.tap("Back to chats")
    time.sleep(2)
    p.tap("Interns", exact=True, last=True)
    time.sleep(4)
    p.shot("interns")
    if not p.tap("New Intern", exact=True):
        return result("an Intern can be made here", False)
    time.sleep(3)
    p.shot("new-intern")
    p.tap("Name", exact=True)
    p.type("zz phone intern")
    result("the name is whole", p.find("zz phone intern"))
    p.back()
    p.shot("new-intern-filled")
    p.tap("Create", exact=True)
    time.sleep(20)
    p.shot("intern-created")
    if p.find("zz phone intern"):
        p.tap("zz phone intern")
        time.sleep(3)
    end = time.time() + 60
    while time.time() < end and p.left() > 15 and not p.find("Submit answers"):
        time.sleep(4)
    p.shot("intern-chat")
    result("the new Intern is there", p.find("zz phone intern"))
    result("it asks its first question by itself", p.find("Submit answers"))


def internreply():
    p.open()
    if not p.find("zz phone intern"):
        return result("an Intern's chat is open", False)
    if p.find("Submit answers"):
        p.shot("intern-question")
        p.tap("Other answer")
        p.type("Just say hello for now")
        p.back()
        p.tap("Submit answers")
        time.sleep(20)
        p.shot("intern-answered")
    write("Reply with only the word mango spelled backwards.", "to-intern")
    reply("ognam", "message to an Intern", 110)


def signout():
    to_list()
    p.tap("More", exact=True, last=True)
    p.tap("Settings", exact=True)
    p.shot("settings")
    if not p.find("Sign out"):
        for label in ("phone@zuse.invalid", "Account", "Zuse account"):
            if p.find(label):
                p.tap(label)
                break
    p.swipe()
    p.shot("account")
    p.tap("Sign out", exact=True)
    p.tap("Sign out", exact=True, last=True)
    time.sleep(3)
    p.shot("signed-out")
    result("signed out", p.find("Sign in"))


if os.path.exists(STOP) and PART != "signout":
    print("NOT COVERED:", PART, "- stopped earlier, at:", open(STOP).read())
    sys.exit(1)
try:
    globals()[PART]()
except Exception as error:
    # Its text could name something of the account.
    print("PART FAILED", PART, type(error).__name__)
    failed.append(PART)
    try:
        p.shot("failed-" + PART)
    except Exception:
        pass
print("could not find:", [w for w in p.problems if re.search(r"zz phone|^[A-Z<]", w) and not re.search(r"Opus|Sonnet|Haiku|Fable|GPT", w)])
sys.exit(1 if failed or p.problems else 0)

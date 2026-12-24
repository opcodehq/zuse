"""The app used on staging as a person would, one short part per token. The log gets only this file's own
words: everything read from the screen goes into the encrypted pictures."""
import os, re, sys, time
from phone import Phone, seed, b64, shell

NAME = "zz phone one"
p = Phone()
PART = sys.argv[1]


failed = []


def result(what, good, since=None):
    if not good:
        failed.append(what)
    print(f"RESULT {what}: {'yes' if good else 'NO'}" + (f" after {time.time() - since:.0f}s" if since else ""), flush=True)


def consent():
    if p.find("Allow", True):
        p.shot("consent")
        p.tap("Allow", exact=True)


def write(text, name, label="Send message"):
    p.tap("<field>", exact=True, last=True)
    p.type(text)
    p.shot(name + "-typed")
    sent = p.tap(label, exact=True, last=True)
    p.shot(name + "-just-sent")
    consent()
    return sent


def reply(word, name, seconds=150):
    """Waits for a word nobody typed, with a picture now and then of what the wait looks like."""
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
    result(name + " in this part", False, since)
    return False


def settled(seconds=60):
    end = time.time() + seconds
    while time.time() < end and p.left() > 8 and p.find("Stop response"):
        time.sleep(1.5)


def into_chat():
    p.open()
    if not p.find("<field>", True) or p.find("New chat", True):
        p.tap("zz phone")
        time.sleep(3)


def signin():
    claims = {"sub": "user_01M0HA239JJ7P73AA1X5M8KDHF", "email": "phone@zuse.invalid", "exp": 4102444800}
    seed({"account": {"access_token": f"e30.{b64(claims)}.test", "refresh_token": "test", "user": {"first_name": "Phone"}}})
    p.open()
    result("the chat list opens", p.wait("New chat", 40))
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
    models = [r for r in p.seen() if re.search(r"Opus|Sonnet|Haiku|Fable|GPT|Choose model", r[0])]
    if models:
        p.tap(models[-1][0], exact=True, last=True)
        p.shot("new-chat-models")
        if p.find("Claude", True):
            p.tap("Claude", exact=True)
            time.sleep(1)
            p.shot("new-chat-models-claude")
        p.tap("Close models")
    write("zz phone one. Reply with only the word zebra spelled backwards.", "first-message", "Start cloud chat")
    time.sleep(3)
    p.shot("first-message-3s")
    reply("arbez", "first message", 100)


def firstreply():
    into_chat()
    reply("arbez", "first message, later part", 150)


def rename():
    into_chat()
    settled()
    p.tap("Chat actions")
    p.shot("chat-actions")
    if p.tap("Rename"):
        p.tap("<field>", exact=True, last=True)
        shell("input keyevent KEYCODE_MOVE_END; input keyevent --longpress $(printf 'KEYCODE_DEL %.0s' $(seq 1 90))")
        p.type(NAME)
        p.shot("rename")
        p.tap("Save", exact=True)
        time.sleep(2)
        p.shot("renamed")


def second():
    into_chat()
    write("Reply with only the word tiger spelled backwards.", "second-message")
    reply("regit", "second message", 90)
    settled()


def whilerunning():
    into_chat()
    settled()
    write("Run this in the shell and wait for it: sleep 60; echo done. Then reply with only the word camel spelled backwards.", "long-turn")
    result("shows that it works", p.wait("Stop response", 30))
    write("Then reply with only the word otter spelled backwards.", "follow-up")
    result("the follow-up waits in the queue", p.wait("Queued: Then reply", 15))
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
    reply("lemac", "long turn", 70)


def followup():
    into_chat()
    reply("retto", "the queued follow-up", 120)
    settled()
    p.shot("after-follow-up")


def model():
    into_chat()
    settled()
    p.tap("<field>", exact=True, last=True)
    names = [r for r in p.seen() if re.search(r"Opus|Sonnet|Haiku|Fable|GPT", r[0])]
    p.shot("model-before")
    if not names:
        return result("the model button is there", False)
    p.tap(names[-1][0], exact=True, last=True)
    p.shot("model-picker")
    for other in ("Haiku", "Sonnet", "Opus"):
        rows = [r for r in p.find(other) if r[0] != names[-1][0] and r[0].split(" ·")[0] not in names[-1][0]]
        if rows:
            p.tap(rows[0][0], exact=True)
            break
    p.shot("model-picked")
    if p.find("Close models"):
        p.tap("Close models")
    write("Reply with only the word panda spelled backwards.", "new-model")
    reply("adnap", "message on the other model", 90)
    p.shot("model-after")


def question():
    into_chat()
    settled()
    write("Use your question tool to ask me which colour I like, with the options Red, Green and Blue. After my answer reply with only that colour spelled backwards, in lower case.", "ask")
    result("the question shows", p.wait("Submit answers", 80))
    p.shot("question")
    p.tap("Green", last=True)
    p.shot("question-tapped")
    p.tap("Submit answers")
    p.shot("question-submitted")
    reply("neerg", "the tapped answer", 60)


def typedquestion():
    into_chat()
    settled()
    write("Use your question tool to ask me which animal I like, with the options Cat and Dog. After my answer reply with only that animal spelled backwards, in lower case.", "ask-again")
    result("the second question shows", p.wait("Submit answers", 80))
    p.tap("Other answer")
    p.type("horse")
    p.shot("question-typed")
    if not p.tap("Submit answers", 4):
        p.back()
        p.tap("Submit answers")
    p.shot("typed-submitted")
    reply("esroh", "the typed answer", 60)


def reopen():
    p.close()
    p.open()
    time.sleep(2)
    p.shot("reopened")
    p.tap("zz phone")
    time.sleep(1)
    p.shot("reopened-chat-1s")
    time.sleep(5)
    p.shot("reopened-chat-6s")
    result("the chat still has its last reply", p.find("esroh") or p.find("neerg"))


def sleep():
    p.close()
    p.open()
    p.wait("zz phone", 30)
    p.hold("zz phone")
    p.shot("chat-menu")
    p.tap("Pause", exact=True)
    p.shot("pause-confirm")
    p.tap("Pause", exact=True, last=True)
    time.sleep(45)
    p.shot("paused")
    p.tap("zz phone")
    time.sleep(4)
    p.shot("asleep-chat")
    write("Reply with only the word lemon spelled backwards.", "to-sleeping")
    reply("nomel", "message to a sleeping computer", 60)


def woken():
    into_chat()
    reply("nomel", "message to a sleeping computer, later part", 140)


def intern():
    into_chat()
    settled()
    p.back()
    p.tap("Interns", exact=True, last=True)
    time.sleep(4)
    p.shot("interns")
    if not p.tap("New Intern", exact=True):
        return result("an Intern can be made here", False)
    time.sleep(3)
    p.shot("new-intern")
    p.tap("Name", exact=True)
    p.type("zz phone intern")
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


def internreply():
    p.open()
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
    p.close()
    p.open()
    p.tap("More", exact=True, last=True)
    p.tap("Settings", exact=True)
    p.shot("settings")
    if not p.find("Sign out"):
        for label in ("Account", "Zuse account", "Zuse Cloud"):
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

"""An awake cloud computer, as much of it as a phone sees: turns that take time, Stop, a queue, a
question, Interns, sleep. Its chat is listed twice, as a real one lists it: the thread, and in it the
first conversation under an id of its own."""
import re, threading, time

LOCK = threading.RLock()
REVISION = [10]


def now():
    return int(time.time() * 1000)


def bump():
    REVISION[0] += 1
    return REVISION[0]


def reply_to(text):
    word = re.findall(r"the word (\w+) spelled backwards", text)
    return word[-1][::-1] if word else "Done: " + text[:60]


class Conversation:
    def __init__(self, computer, id, settings, entries=()):
        self.computer, self.id, self.entries, self.records = computer, id, list(entries), {}
        self.settings, self.settings_revision = dict(settings), 3
        self.turn, self.paused = None, False

    def send(self, id, text, more=None):
        """A repeated send of one message is the same message."""
        if id in self.records:
            return self.records[id]
        r = {"messageId": id, "sessionId": self.id, "state": "accepted", "attempt": 1, "noticeOpen": False, "canRetry": False,
             "revision": bump(), "acceptedAt": now(), "intent": "run", "queueId": id, "origin": "app", "input": {"text": text, "attachments": []}, **(more or {})}
        self.records[id] = r
        if self.turn:
            r.update(state="held", heldReason="turn-running", intent="queue", position=len(self.waiting()) + 1)
        else:
            self.start(r)
        return r

    def waiting(self):
        return sorted((r for r in self.records.values() if r["state"] == "held"), key=lambda r: r["acceptedAt"])

    def start(self, r):
        self.paused = False
        r.pop("heldReason", None)
        r.update(state="accepted", intent="run", revision=bump())
        # Told so, the first try takes long enough to be stopped before anything of it has begun.
        slow = r["attempt"] == 1 and "before it starts" in r["input"]["text"]
        self.turn = {"record": r, "begins": time.time() + (40 if slow else 1.5), "ends": None, "asks": False}

    def began(self):
        r, text = self.turn["record"], self.turn["record"]["input"]["text"]
        id = r["messageId"] + ("" if r["attempt"] == 1 else f"-{r['attempt']}")
        nap = re.search(r"\bsleep (\d+)", text)
        self.turn.update(ends=time.time() + (int(nap[1]) if nap else 3), asks="request_user_input" in text, answer=id + "-a")
        r.update(state="started", startedAt=now(), revision=bump())
        self.entries.append({"id": r["messageId"], "role": "user", "status": "complete", "createdAt": now(), "parts": [{"id": "t0", "kind": "text", "text": text}]})
        self.entries.append({"id": id + "-a", "role": "assistant", "status": "streaming", "createdAt": now(), "parts": []})

    def ask(self):
        self.turn.update(asks=False, ends=None, question="q-" + self.turn["answer"])
        self.entries[-1]["parts"].append({"id": "q", "kind": "input", "requestId": self.turn["question"], "resolved": False,
                                          "questions": [{"id": "colour", "question": "Which colour do you like?", "options": ["Red", "Green", "Blue"], "multiSelect": False}]})

    def answer(self, command):
        if self.turn and command.get("requestId") == self.turn.get("question"):
            label = command["answers"][0]["labels"][0]
            self.entries[-1]["parts"][-1]["resolved"] = True
            self.turn.update(ends=time.time() + 2, says=label.lower()[::-1], question=None)

    def finish(self, status="complete", said=True):
        r, entry = self.turn["record"], self.entries[-1]
        if said:
            entry["parts"].append({"id": "t1", "kind": "text", "text": self.turn.get("says") or reply_to(r["input"]["text"])})
        entry.update(status=status, durationMs=now() - entry["createdAt"])
        r.update(state="finished" if said else "cancelled", revision=bump())
        self.turn = None

    def stop(self):
        """What has not begun ends with a word about it and a Retry; the queue waits for the person."""
        if not self.turn:
            return
        r = self.turn["record"]
        if self.turn["ends"] is None and "answer" not in self.turn:
            r.update(state="interrupted", outcomeCode="stopped", noticeOpen=True, canRetry=True, revision=bump())
            self.turn = None
        else:
            self.finish("aborted", said=False)
        self.paused = bool(self.waiting())

    def act(self, id, verb):
        r = self.records[id]
        if verb == "cancel":
            r.update(state="cancelled", noticeOpen=False)
        elif verb == "dismiss":
            r.update(noticeOpen=False, canRetry=False)
        elif verb == "retry":
            r.update(attempt=r["attempt"] + 1, noticeOpen=False, canRetry=False)
            r.pop("outcomeCode", None)
            self.start(r)
        elif verb == "send-now":
            self.stop()
            self.start(r)
        r["revision"] = bump()
        return r

    def tick(self):
        t = self.turn
        if t and "answer" not in t:
            if time.time() > t["begins"]:
                self.began()
        elif t and t["asks"]:
            self.ask()
        elif t and t["ends"] and time.time() > t["ends"]:
            self.finish()
        elif not t and not self.paused and self.waiting():
            self.start(self.waiting()[0])

    def status(self):
        return "idle" if not self.turn else "awaitingInput" if self.turn.get("question") else "working"

    def page(self):
        return {"records": list(self.records.values()), "revision": REVISION[0], "more": False, **({"paused": {"by": "person"}} if self.paused else {}),
                "settings": {"sessionId": self.id, "settings": self.settings, "revision": self.settings_revision, "fixed": []}}


class Computer:
    def __init__(self, name, title, settings, entries=(), starting=0, project="p"):
        self.name, self.title, self.project, self.settings = name, title, project, settings
        self.first = Conversation(self, "s-" + name, settings, entries)
        self.talks = {self.first.id: self.first}
        self.interns, self.gone = [], False
        self.state, self.until, self.doors = ("provisioning" if starting else "ready"), time.time() + starting, 0

    def tick(self):
        if self.state in ("provisioning", "resuming") and time.time() > self.until:
            self.state = "ready"
        if self.state == "ready":
            for talk in self.talks.values():
                talk.tick()

    def control(self, verb):
        if verb == "pause":
            self.state, self.doors = "paused", self.doors + 1
        elif verb == "resume" and self.state == "paused":
            self.state, self.until = "resuming", time.time() + 4
        elif verb == "delete":
            self.gone, self.doors = True, self.doors + 1

    def row(self, id, title, **more):
        return {"id": id, "spaceId": "space", "deviceId": "w-" + self.name, "cwd": "/work", "title": title, "createdAt": "2026-12-24T10:00:00Z", "config": self.settings, **more}

    def chats(self):
        thread = "c-" + self.name
        return [self.row(thread, self.title), self.row(self.first.id, self.title, threadId=thread)] + [
            self.row(i["coordinatorChatId"], i["config"]["name"]) for i in self.interns]

    def running(self):
        at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        return [{"chatId": t.id, "status": t.status(), "updatedAt": at} for t in self.talks.values()]

    def intern(self, params):
        action = params["action"]
        if action["type"] != "create":
            raise ValueError("not in the stand-in")
        id = params["zapperId"]
        made = {"id": id, "revision": 1, "activityRevision": 0, "config": action["config"], "status": "active", "coordinatorChatId": f"zapper-{id}-0",
                "previousCoordinatorChats": [], "workers": [], "decisions": []}
        talk = Conversation(self, made["coordinatorChatId"], self.settings)
        self.talks[talk.id] = talk
        self.interns.append(made)
        # It speaks first only when asked to, as the real one.
        if params.get("introduce"):
            talk.send("zapper-introduction-" + id, "Introduce yourself with your request_user_input tool.", {"origin": "self-started"})
        return made

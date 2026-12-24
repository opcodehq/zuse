#!/usr/bin/env python3
"""Stand-in for the provider CLI: its stream-json wire, driven by a scripted model.

The process stays up between turns, as the CLI does: it answers control
requests (initialize, set_model, interrupt), takes each stdin user message
through queued, started and completed, and replays it. What the model "says"
is decided here from the message alone, first match wins:

- a rate limit or a fault the fixture reports for this turn (`/fixture/model`);
- `live-call-tool` with an `mcp__…` word: that MCP tool is called for real;
- "question tool": one sentence of hello, then one question through the
  question tool; the reply after the answer repeats the answer;
- "Start one worker thread now. Its objective: X When it reports": the Intern's
  own delegate command, called for real with the placement its brief names;
- "Start one worker thread on each of these models now: harness/model, … Each
  replies with the word X": one delegate command per model, naming it; the
  reply passes on why the engine refused one;
- "Message each of these threads now: chat id, … Each replies with the word X":
  one message command per thread, naming no model;
- a thread's report (it names a `gate-worker-…` token): the reply passes on
  the token;
- "run the shell command `X`": a shell call that shows as running. `sleep N`
  is not slept through: it ends when a message arrives for the turn, or after
  N seconds, so a steer or a queued message is taken up at the next step,
  as the CLI does, without the wait. `sleep N; Y` waits at most
  NAP_SECONDS, then runs Y. Any other command runs for real, after the owner
  allows it when the run asks before acting; a request to "report the output"
  is answered with it;
- "run the shell command `sleep N`, and read no message before it ends": as
  above, but a message that arrives waits the whole time;
- "single word: X": the reply is X, followed by the model that answered and
  any "code word" the message or a steered one asked for;
- anything else: the fixture's reply.

A message with an image attached adds how many images the model read.
"""
import json
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import threading
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

DEFAULT_MODEL = "claude-sonnet-4-6"
THINK_SECONDS = 2.0
NAP_SECONDS = 90.0
OUT = threading.Lock()


def note(direction, frame):
    """One line per wire frame in TEAM_LIVE_MODEL_LOG, for reading a failed run."""
    path = os.environ.get("TEAM_LIVE_MODEL_LOG")
    if not path:
        return
    kind = frame.get("type") if frame else "stdin closed"
    detail = ""
    if frame:
        body = frame.get("request") or frame.get("response") or {}
        detail = " ".join(str(part) for part in (
            frame.get("subtype"), body.get("subtype"), body.get("tool_name"),
            frame.get("state"), frame.get("priority"),
            (frame.get("uuid") or frame.get("command_uuid") or frame.get("request_id")
             or body.get("request_id") or "")[:13],
            json.dumps((frame.get("message") or {}).get("content") or body.get("response")
                       or frame.get("result") or "")
            # A user message in full: flows read which ones the agent got.
            [:None if kind == "user" else 600]) if part)
    try:
        with open(path, "a") as log:
            log.write(f"{time.time():.3f} pid={os.getpid()} {direction} {kind} {detail}\n")
    except OSError:
        pass


def emit(frame_type, **fields):
    frame = {"type": frame_type, **fields}
    with OUT:
        print(json.dumps(frame), flush=True)
    if frame_type != "stream_event":
        note(">", frame)


def argument(name):
    for index, word in enumerate(sys.argv):
        if word == name and index + 1 < len(sys.argv):
            return sys.argv[index + 1]
        if word.startswith(name + "="):
            return word.split("=", 1)[1]
    return None


def request(prompt, tool, model, images, turn=True):
    authority = os.environ["ZUSE_LOCAL_DIRECTORY_ORIGIN"].rstrip("/")
    connection = (os.environ.get("ANTHROPIC_API_KEY") or os.environ.get("ANTHROPIC_AUTH_TOKEN")
                  or "account-login")
    if prompt == "Team Live probe secret precedence":
        marker = os.environ.get("TEAM_LIVE_SECRET_PROBE")
        scope = {"fixture-shared": "shared", "fixture-personal": "personal"}.get(marker, "absent")
        prompt += f" [{scope}]"
    payload = json.dumps({"prompt": prompt, "connection": connection, "tool": tool,
                          "model": model, "images": images, "turn": turn}).encode()
    try:
        with urlopen(Request(authority + "/fixture/model", payload,
                             {"Content-Type": "application/json"}), timeout=5) as response:
            return json.load(response)
    except HTTPError as error:
        if error.code != 429:
            raise
        return json.load(error)


def call_tool(tool, arguments):
    if "--mcp-config" not in sys.argv:
        return {"isError": True, "content": [{"type": "text", "text": "No MCP server configured"}]}
    config = json.loads(sys.argv[sys.argv.index("--mcp-config") + 1])
    _, name, method = tool.split("__", 2)
    server = config.get("mcpServers", {}).get(name)
    if not server or "command" not in server:
        return {"isError": True, "content": [{"type": "text", "text": "Unknown fixture MCP server"}]}
    frames = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                    "clientInfo": {"name": "Team Live", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": method, "arguments": arguments}},
    ]
    process = subprocess.Popen([server["command"], *server.get("args", [])],
                               env={**os.environ, **server.get("env", {})},
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    with process:
        try:
            for frame in frames:
                process.stdin.write(json.dumps(frame) + "\n")
                process.stdin.flush()
                if "id" not in frame:
                    continue
                while line := process.stdout.readline():
                    reply = json.loads(line)
                    if reply.get("id") == frame["id"]:
                        break
                else:
                    raise RuntimeError("MCP server closed without a result")
            return reply.get("result") or {"isError": True, "content": [
                {"type": "text", "text": json.dumps(reply.get("error", {}))}]}
        finally:
            process.terminate()


class Stopped(Exception):
    """The turn in flight was interrupted, or a message asked to replace it."""


class Cli:
    def __init__(self):
        self.inbox = queue.Queue()
        self.waiting = []          # stdin user messages no turn has taken up yet
        self.answers = {}          # our control requests the host has answered
        self.closed = False
        self.interrupted = False
        self.model = argument("--model") or DEFAULT_MODEL
        self.session = argument("--resume") or f"team-live-{uuid4().hex}"
        self.asks = (argument("--permission-mode") or "default") == "default"
        self.replays = "--replay-user-messages" in sys.argv
        self.tools = argument("--tools") != ""   # a title run launches with none
        self.started = False
        # What the model is sent of messages without a complete answer, as
        # (role, text): the real program keeps a message a newer one cut off,
        # with the half-written answer if there is one.
        self.open = []
        self.written = ""          # what the model has said of its answer so far
        self.requests = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in sys.stdin:
            if line.strip():
                self.inbox.put(json.loads(line))
        self.inbox.put(None)

    def pump(self, timeout=None):
        """Take one stdin frame, or none within `timeout`."""
        try:
            frame = self.inbox.get(timeout=timeout)
        except queue.Empty:
            return
        note("<", frame)
        if frame is None:
            self.closed = True
        elif frame["type"] == "control_request":
            self.control(frame)
        elif frame["type"] == "control_response":
            response = frame.get("response", {})
            self.answers[response.get("request_id")] = response.get("response") or {}
        elif frame["type"] == "user":
            self.lifecycle(frame, "queued")
            self.waiting.append(frame)

    def control(self, frame):
        body = frame.get("request", {})
        answer = {}
        if body.get("subtype") == "initialize":
            answer = {"models": [{"value": DEFAULT_MODEL, "displayName": "Sonnet"}], "commands": []}
        elif body.get("subtype") == "set_model":
            self.model = body.get("model") or DEFAULT_MODEL
        elif body.get("subtype") == "interrupt":
            self.interrupted = True
            if body.get("cancel_queued"):
                for message in self.waiting:
                    self.lifecycle(message, "cancelled")
                self.waiting.clear()
        emit("control_response", response={"subtype": "success", "request_id": frame["request_id"],
                                           "response": answer})

    @staticmethod
    def lifecycle(message, state):
        if message.get("uuid"):
            emit("command_lifecycle", command_uuid=message["uuid"], state=state)

    def wait(self, done, seconds=None):
        """Pump until `done()`; a stop or a closed stdin ends the turn instead."""
        until = None if seconds is None else time.monotonic() + seconds
        while not done():
            if self.interrupted or self.closed:
                raise Stopped
            if self.replaced():
                raise Stopped
            left = None if until is None else until - time.monotonic()
            if left is not None and left <= 0:
                return False
            self.pump(left)
        return True

    def replaced(self):
        """A message asks to be read now, in place of the turn in flight."""
        return any(message.get("priority") == "now" for message in self.waiting)

    def ask(self, tool, tool_input):
        """A permission or question request to the host; returns its answer."""
        self.requests += 1
        request_id = f"team-live-request-{self.requests}"
        emit("control_request", request_id=request_id,
             request={"subtype": "can_use_tool", "tool_name": tool, "input": tool_input})
        self.wait(lambda: request_id in self.answers)
        return self.answers.pop(request_id)

    def say(self, text):
        self.written = ""
        for part in re.findall(r"\S*\s*", text)[:-1]:
            self.pump(0)
            if self.interrupted or self.replaced():
                raise Stopped
            self.written += part
            emit("stream_event", event={"type": "content_block_delta",
                                        "delta": {"type": "text_delta", "text": part}})
        self.whole(text)
        self.written = ""

    def whole(self, text):
        emit("assistant", message={"role": "assistant", "model": self.model,
                                   "content": [{"type": "text", "text": text}]})

    def use(self, name, tool_input):
        tool_id = f"toolu_{uuid4().hex}"
        emit("assistant", message={"role": "assistant", "model": self.model, "content": [
            {"type": "tool_use", "id": tool_id, "name": name, "input": tool_input}]})
        return tool_id

    @staticmethod
    def result_of(tool_id, content, failed=False):
        emit("user", message={"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": tool_id, "content": content,
             "is_error": failed}]})

    def take_up(self, message):
        self.lifecycle(message, "started")
        if self.replays and message.get("uuid"):
            emit("user", uuid=message["uuid"], isReplay=True, parent_tool_use_id=None,
                 message=message["message"])

    def read_by_model(self, text):
        """The model is sent `text` after what it has not fully answered."""
        if self.open and self.open[-1][0] == "user":
            text = f"{self.open.pop()[1]}\n{text}"
        self.open.append(("user", text))
        if len(self.open) > 1 or "\n" in text:
            note("=", {"type": "sent", "result": self.open})

    def end(self, reply=None, error=None):
        fields = {"session_id": self.session, "usage": {"input_tokens": 1, "output_tokens": 1}}
        if error is None:
            emit("result", subtype="success", is_error=False, result=reply, **fields)
        else:
            emit("result", subtype="error_during_execution", is_error=True, errors=[error], **fields)

    def run(self):
        while True:
            if not self.waiting:
                if self.closed:
                    return
                self.pump()
                continue
            message = self.waiting.pop(0)
            self.interrupted = False
            self.written = ""
            taken = [message]
            try:
                self.turn(message, taken)
                state = "completed"
                self.open.clear()
            except Stopped:
                state = "cancelled"
                if self.interrupted or not self.replaced():
                    self.open.clear()
                    self.end(error="[ede_diagnostic] turn aborted by the host")
                elif self.written:
                    # Cut while writing: the half answer stays as it is.
                    self.open.append(("assistant", self.written))
                    self.whole(self.written)
                    self.end(self.written)
                else:
                    # Cut before the first byte: the next message joins it.
                    self.end(error="[ede_diagnostic] turn aborted by a newer message")
            for each in taken:
                self.lifecycle(each, state)

    def turn(self, message, taken):
        if not self.started:
            self.started = True
            emit("system", subtype="init", model=self.model, cwd=os.getcwd(),
                 session_id=self.session, tools=["Bash", "AskUserQuestion"])
        self.take_up(message)
        content = message["message"]["content"]
        blocks = content if isinstance(content, list) else [{"type": "text", "text": content}]
        text = "\n".join(block.get("text", "") for block in blocks if block.get("type") == "text")
        self.read_by_model(text)
        images = sum(block.get("type") == "image" for block in blocks)
        tool = next((word for word in text.split() if word.startswith("mcp__")), None)
        answer = request(text, tool, self.model, images, self.tools)
        if "resetsAt" in answer:
            emit("rate_limit_event", rate_limit_info={
                "status": "rejected", "rateLimitType": "five_hour", "resetsAt": answer["resetsAt"]})
            return self.end(error="rate_limit")
        if answer.get("tool"):
            _, _, raw = text.partition("live-tool-args=")
            arguments = json.JSONDecoder().raw_decode(raw.lstrip())[0] if raw.strip() else {}
            tool_id = self.use(answer["tool"], arguments)
            result = call_tool(answer["tool"], arguments)
            self.result_of(tool_id, result.get("content", []), result.get("isError", False))
        if text == "live-fork-push":
            push = subprocess.run([str(Path(__file__).resolve().with_name("git-fixture.sh")),
                                   "push", "https://github.com/bruno/test.git",
                                   "HEAD:refs/heads/team-live-round2"],
                                  capture_output=True, text=True, timeout=30)
            answer["reply"] = f"Fixture fork push exited {push.returncode}."
        reply = answer["reply"]
        # An owner who wrote "Never ask questions" into the Intern's purpose gets none.
        if self.tools and "question tool" in text and not re.search(
                r"never ask questions", argument("--append-system-prompt") or "", re.I):
            reply = self.question()
        steered = []
        # An Intern's turn restates its board and open requests first; only
        # the owner's message or a thread's update after them is new.
        said = re.split(r"\n## (?:User message|Automated update[^\n]*)\n", text)[-1]
        # An update sent on by another computer says first who it is from.
        update = re.match(r"(?:\[Message from [^\n]*\]\n\n)?Activity update", said)
        if self.tools and (objective := re.search(
                r"Start one worker thread now\. Its objective: (.+?) When it reports", said, re.S)):
            reply = self.delegate(objective.group(1), "claude-code", self.model)
        elif self.tools and not update and (chosen := re.search(
                r"Start one worker thread on each of these models now: (\S+(?:, \S+)*)\. "
                r"Each replies with the word (\w+)", said)):
            reply = "\n".join(
                self.delegate(f"Reply with the single word: {chosen.group(2)}", *choice.split("/", 1))
                for choice in chosen.group(1).split(", "))
        elif self.tools and not update and (told := re.search(
                r"Message each of these threads now: (\S+(?:, \S+)*)\. "
                r"Each replies with the word (\w+)", said)):
            reply = "\n".join(
                self.command({"type": "messageWorker", "chatId": thread, "automatic": True,
                              "text": f"Reply with the single word: {told.group(2)}"},
                             "I messaged the thread.")
                for thread in told.group(1).split(", "))
        elif update and (token := re.search(r"gate-worker-[0-9a-f]+", said)):
            reply = f"The thread reported: {token.group()}"
        elif self.tools and not update and (command := re.search(r"[Rr]un the shell command `([^`]+)`", said)):
            steered, output = self.shell(command.group(1), taken, "read no message" not in said)
            if "report the output" in said:
                reply = f"Status: done. The output is: {output}"
        # Everything without a complete answer is answered, the oldest first.
        words = [word for role, said_before in self.open if role == "user"
                 for word in re.findall(r"single word: (\w+)", said_before)]
        if self.tools:   # an answer that comes as a message, after a sleep
            words += re.findall(r"code word (\w+)", said)
        for each in steered:
            words += re.findall(r"code word (\w+)", each)
        if words:
            reply = f"{' '.join(dict.fromkeys(words))} (answered by {self.model})"
        if images:
            reply += f" I read {images} attached image{'s' if images != 1 else ''}."
        self.say(reply)
        self.end(reply)

    def question(self):
        self.say("Hello, I am the scripted Intern of the loopback stack.")
        asked = {"questions": [{
            "header": "Start", "question": "Where should I start?", "multiSelect": False,
            "options": [{"label": "Review the open work", "description": "Read what is waiting"},
                        {"label": "Nothing today", "description": "Stay idle"}]}]}
        tool_id = self.use("AskUserQuestion", asked)
        allowed = self.ask("AskUserQuestion", asked)
        answers = (allowed.get("updatedInput") or {}).get("answers") or {}
        chosen = "; ".join(str(value) for value in answers.values()) or "no answer"
        self.result_of(tool_id, f"The owner answered: {chosen}")
        return f"Hello back. Your answer was: {chosen}"

    def delegate(self, objective, harness, model):
        """Start a worker thread as an Intern does: its delegate command."""
        place = self.place()
        if not place:
            return "I have no brief that names a place for a thread."
        command = f"gate-{uuid4().hex}"
        return self.command({
            "type": "delegate", "base": "origin/main",
            "model": {"harness": harness, "model": model},
            "worker": {"chatId": f"zapper-worker-{command}", "deviceId": place[0],
                       "spaceId": place[1], "objective": objective, "followups": 0}},
            "I started the thread.", command)

    @staticmethod
    def place():
        """The device and project the Intern's brief names for a thread. Before
        0.29 the brief names none and says to look for it with this tool."""
        brief = argument("--append-system-prompt") or ""
        if named := re.search(r'deviceId "([^"]+)", spaceId "([^"]+)"', brief):
            return named.groups()
        if "zapperId" not in brief:
            return None
        listed = call_tool("mcp__zuse__list_projects", {})
        text = "".join(block.get("text", "") for block in listed.get("content", []))
        projects = [] if listed.get("isError") else json.loads(text)["projects"]
        return next(((each["deviceId"], each["id"]) for each in projects), None)

    def command(self, action, done, command=None):
        """One Intern command, called for real; says `done`, or why it failed."""
        # Runtimes before 0.29 name the Intern, and its tool, by an older word.
        intern = re.search(r'(internId|zapperId) "([^"]+)"', argument("--append-system-prompt") or "")
        arguments = {"commandId": command or f"gate-{uuid4().hex}",
                     intern.group(1): intern.group(2), "action": action}
        tool = f"mcp__zuse__{intern.group(1).removesuffix('Id')}_command"
        tool_id = self.use(tool, arguments)
        result = call_tool(tool, arguments)
        failed = result.get("isError", False)
        self.result_of(tool_id, result.get("content", []), failed)
        if not failed:
            return done
        why = " ".join(block.get("text", "") for block in result.get("content", []))
        return f"That could not be done. {why}"

    def shell(self, command, taken, looks_up=True):
        """Run `command` as the shell tool; returns the messages steered in
        while it ran, and its output."""
        tool_input = {"command": command, "description": "Scripted shell call"}
        tool_id = self.use("Bash", tool_input)
        # As the CLI does, a command that only reads or waits runs unasked.
        harmless = command.split()[0] in ("sleep", "echo", "pwd", "ls", "cat", "true", "date")
        if self.asks and not harmless and self.ask("Bash", tool_input).get("behavior") != "allow":
            self.result_of(tool_id, "The owner did not allow this command.", failed=True)
            return [], ""
        nap = re.fullmatch(r"sleep (\d+(?:\.\d+)?)(?:; (.+))?", command.strip())
        output = ""
        if nap:
            seconds, command = float(nap.group(1)), nap.group(2)
            self.wait(lambda: looks_up and bool(self.waiting), min(seconds, NAP_SECONDS) if command else seconds)
        if command:
            ran = subprocess.run(command, shell=True, capture_output=True, text=True, timeout=120)
            output = (ran.stdout + ran.stderr).strip()
        self.result_of(tool_id, output)
        steered = []
        while self.waiting:
            message = self.waiting.pop(0)
            self.take_up(message)
            taken.append(message)
            content = message["message"]["content"]
            steered.append(content if isinstance(content, str) else "\n".join(
                block.get("text", "") for block in content if block.get("type") == "text"))
            self.read_by_model(steered[-1])
            request(steered[-1], None, self.model, 0)   # what the model read is on record
        if steered:
            # The step that reads a steered message takes a model a moment.
            self.wait(lambda: False, THINK_SECONDS)
        return steered, output


if "--version" in sys.argv:
    print("2.1.228")
    sys.exit(0)

Cli().run()

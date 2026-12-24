"""The cloud API the staging app talks to, answered on this machine: one chat per state to look at."""
import base64, hashlib, json, os, ssl, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

NOW = int(time.time() * 1000)
CHATS = {
    "normal": "Fix the login redirect",
    "neverran": "Never ran",
    "kept": "Model not offered",
    "picker": "Choose a model",
    "nolist": "No model list",
    "early": "Settings on their way",
    "deleted": "Computer deleted",
    "credits": "Needs credits",
    "queue": "Waiting messages",
    "outage": "Cloud out of order",
    "live": "Computer awake",
    "intern": "Audit the sitemap",
}
HISTORY = [
    {"role": "user", "text": "The login page sends people back to the start page. Can you fix it?"},
    {"role": "assistant", "text": "I found it. The redirect dropped the page people came from. It now keeps it, and I added a test."},
]
OPUS = {"harness": "claude-code", "model": "claude-opus-5", "sandbox": "workspace-write", "modelOptions": {}, "plan": False, "reasoning": None}


def record(chat, id, state, text, at, **more):
    files = more.pop("files", [])
    value = {"messageId": id, "sessionId": "s-" + chat, "state": state, "attempt": 1, "noticeOpen": False,
             "canRetry": False, "revision": 5, "acceptedAt": at, "intent": "run", "queueId": id, "origin": "app",
             "input": {"text": text, "attachments": [{"assetId": n, "originalName": n, "mediaType": "image/png", "byteSize": 9} for n in files]}}
    value.update(more)
    return value


ended = dict(noticeOpen=True, canRetry=True)
RECORDS = {c: {} for c in CHATS}
SETTINGS = {c: dict(OPUS) for c in CHATS}


def add(chat, *args, **more):
    r = record(chat, *args, **more)
    RECORDS[chat][r["messageId"]] = r


add("neverran", "n1", "interrupted", "Also update the sign-up page the same way.", NOW - 60000, outcomeCode="runtime_lost", **ended)
add("neverran", "n2", "failed", "And check this screenshot, the button is cut off on small phones.", NOW - 40000, outcomeCode="model_capacity", files=["checkout-small-phone.png"], **ended)
HEADER = '[Message from Zapper {"zapperId":"i-1","chatId":"c-9","name":"%s","avatar":null%s}]\n\n'
INTERN_HISTORY = [
    {"role": "user", "text": HEADER % ("Release lead", "") + "Audit the sitemap and list every page that answers 404.\n\n[Zapper execution context]\nprivate notes for the agent"},
    {"role": "assistant", "text": "Three pages answer 404: /pricing-old, /blog/draft and /jobs/2024."},
    {"role": "user", "text": HEADER % ("Audit titles \u00b7 Activity", ',"activity":true') + "Status: completed\nTurn: t-1\nDelivery: d-2"},
    {"role": "assistant", "text": "The titles are done too. Nothing else is open."},
]
add("intern", "i1", "accepted", HEADER % ("Release lead", "") + "Now fix those three links.", NOW - 20000, origin="thread")
add("credits", "c1", "held", "Run the whole test suite again.", NOW - 30000, heldReason="plan-or-credits-needed")
add("queue", "q0", "started", "Rewrite the settings page.", NOW - 50000, startedAt=NOW - 49000, deliveredAt=NOW - 49500)
add("queue", "q1", "held", "Then add a dark theme.", NOW - 40000, heldReason="turn-running", intent="queue", position=1)
add("queue", "q2", "held", "Look at these two and match them.", NOW - 30000, heldReason="turn-running", intent="queue", position=2, files=["header.png", "footer.png"])


def workspace(chat):
    gone = chat == "deleted" and STATE["gone"]
    return {"workspaceId": "w-" + chat, "projectId": "p", "chatId": "c-" + chat, "initialSessionId": "s-" + chat,
            "title": CHATS[chat], "repositoryDisplayName": "acme/web", "state": "deleted" if gone else "ready" if chat == "live" else "paused", "rpcProtocol": "zuse-rpc-v1",
            "desiredState": "deleted" if gone else "ready" if chat == "live" else "paused", "runtimeState": "ready" if chat == "live" else "paused", "lastActivityAt": NOW, "branch": "fix-login", "sharing": None}


STATE = {"gone": False, "nolist": True, "early": True}
CATALOG = {"providers": [
    {"id": "claude-code", "name": "Claude", "defaultModel": "claude-opus-5", "models": [
        {"id": "claude-opus-5", "label": "Opus 5"}, {"id": "claude-haiku-5", "label": "Haiku 5"}]}]}


class Api(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, status, value):
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        print(self.command, self.path, status, flush=True)

    def take(self, count):
        data = self.rfile.read(count)
        if len(data) < count:
            raise ConnectionError
        return data

    def say(self, value):
        body = json.dumps(value).encode()
        size = bytes([len(body)]) if len(body) < 126 else b"\x7e" + len(body).to_bytes(2, "big")
        self.wfile.write(b"\x81" + size + body)
        self.wfile.flush()

    def gateway(self, chat):
        """The live connection. Refuses an Origin as the real one does: it knows only the web app's two."""
        self.close_connection = True
        origin = self.headers.get("origin")
        if origin not in (None, "https://zuse.sh", "https://app.zuse.sh"):
            print("GATEWAY", chat, "REFUSED origin", flush=True)
            return self.reply(403, {"error": "workspace_gateway_origin_rejected"})
        asked = [v.strip() for v in self.headers.get("sec-websocket-protocol", "").split(",")]
        if asked != ["zuse-workspace-rust-v1", "standin"]:
            print("GATEWAY", chat, "REFUSED protocol", flush=True)
            return self.reply(401, {"error": "workspace_gateway_rejected"})
        key = self.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        self.send_response(101)
        for name, value in (("upgrade", "websocket"), ("connection", "Upgrade"), ("sec-websocket-protocol", asked[0]),
                            ("sec-websocket-accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())):
            self.send_header(name, value)
        self.end_headers()
        print("GATEWAY", chat, "OPEN", flush=True)
        self.say({"_zuseGateway": "availability", "state": "available"})
        answers = {"EngineInfo": ("ok", {"deviceId": "w-" + chat}), "ListHarnesses": ("ok", []), "WatchSpaces": ("item", []), "WatchChats": ("item", [])}
        try:
            while True:
                kind, size = self.take(2)
                size &= 127
                if size > 125:
                    size = int.from_bytes(self.take(2 if size == 126 else 8), "big")
                mask, data = self.take(4), self.take(size)
                if kind & 15 == 8:
                    break
                if kind & 15 != 1:
                    continue
                frame = json.loads(bytes(b ^ mask[i % 4] for i, b in enumerate(data)))
                if frame.get("method"):
                    key, value = answers.get(frame["method"], ("err", "not in the stand-in"))
                    self.say({"id": frame["id"], key: value})
        except (OSError, ConnectionError):
            pass
        print("GATEWAY", chat, "CLOSED", flush=True)

    def handle_any(self):
        size = int(self.headers.get("content-length") or 0)
        body = json.loads(self.rfile.read(size) or b"{}")
        path = self.path.split("?")[0]
        part = path.strip("/").split("/")
        if path == "/standin":
            STATE.update(body)
            return self.reply(200, STATE)
        fixed = {
            "/v1/cloud/workspaces": {"workspaces": [workspace(c) for c in CHATS]},
            "/v1/cloud/projects": {"projects": [{"projectId": "p", "displayName": "acme/web", "defaultBranch": "main"}]},
            "/v1/workspaces": {"available": True, "workspaces": [{"id": "personal", "name": None, "role": "owner"}]},
            "/v1/environments": {"environments": []},
            "/v1/cloud/context": {"ownerId": "u", "projects": [{"projectId": "p", "displayName": "acme/web", "defaultBranch": "main"}], "agentCatalog": CATALOG, "launchAttachmentLimit": 4},
            "/v1/cloud/capabilities": {"providers": [], "canAllocate": True, "allocationBlockers": []},
        }
        if path in fixed:
            return self.reply(200, fixed[path])
        if len(part) >= 4 and part[2] == "workspaces" and part[3].removeprefix("w-") in CHATS:
            chat = part[3].removeprefix("w-")
            gone = chat == "deleted" and STATE["gone"]
            rest = part[4:]
            if not rest or rest == ["resume"]:
                return self.reply(404, {"error": "cloud_workspace_not_found"}) if gone else self.reply(200, workspace(chat))
            if rest == ["gateway"]:
                return self.gateway(chat)
            if rest == ["gateway", "ticket"]:
                return self.reply(200, {"wsUrl": f"wss://localhost:28701/v1/cloud/workspaces/w-{chat}/gateway", "workspaceId": "w-" + chat, "protocol": "zuse-workspace-rust-v1",
                                        "rpcProtocol": "zuse-rpc-v1", "generation": 1, "gatewayEpoch": 1, "expiresAt": int(time.time() * 1000) + 3600000, "credential": "standin"})
            if rest[-1] == "model-catalog":
                if chat == "nolist" and STATE["nolist"]:
                    return self.reply(503, {})
                # A model the account's agents don't have, so that this list is told from the account's.
                models = CATALOG["providers"][0]["models"] + [{"id": "claude-sonnet-5", "label": "Sonnet 5"}]
                offer = {"id": "claude-code:c1", "agent": "claude-code", "name": "Claude", "defaultModel": "claude-opus-5", "models": models,
                         "payer": {"kind": "connection", "connectionId": "c1", "owner": "personal"}}
                return self.reply(200, {"workspaceId": "w-" + chat, "policyRevision": 1, "catalog": CATALOG, "offers": {"offers": [offer]}})
            if rest[-1] == "task-history":
                return self.reply(200, {"source": "admission", "queuePaused": False, "messageRecordVersion": 1, "messages": []})
            if rest[-1] == "messages" and self.command == "GET" and chat == "early" and STATE["early"]:
                return self.reply(503, {})
            if rest[-1] == "messages" and self.command == "GET":
                if gone:
                    return self.reply(404, {"reason": "conversation-unavailable", "code": "cloud_workspace_not_found"})
                return self.reply(200, {"records": list(RECORDS[chat].values()), "revision": 9, "more": False,
                                        "settings": {"sessionId": "s-" + chat, "settings": SETTINGS[chat], "revision": 3, "fixed": []}})
            if rest[-1] == "messages":
                if chat == "outage":
                    return self.reply(503, {})
                if gone:
                    return self.reply(404, {"reason": "conversation-unavailable", "code": "cloud_workspace_not_found"})
                id, text = body["messageId"], body["content"]["text"]
                asked = body.get("settings") or body["content"].get("settings") or {}
                print("TEXT", chat, json.dumps(text), flush=True)
                print("ASKED", chat, asked.get("harness"), asked.get("model"), flush=True)
                more = {}
                if chat == "kept":  # as if the model asked for were not offered there
                    more = {"settingsKept": "model-not-offered"}
                if id not in RECORDS[chat]:
                    add(chat, id, "accepted", text, int(time.time() * 1000), **more)
                return self.reply(200, {"messageId": id, "state": "accepted", "attempt": 1, "revision": 9, **more})
            if rest[-1] == "act":
                r = RECORDS[chat][rest[-2]]
                verb = body["verb"]
                if verb == "cancel":
                    r.update(state="cancelled", noticeOpen=False)
                elif verb == "dismiss":
                    r.update(noticeOpen=False, canRetry=False)
                elif verb == "retry":
                    r.update(state="accepted", noticeOpen=False, canRetry=False, attempt=2)
                    r.pop("outcomeCode", None)
                r["revision"] += 1
                return self.reply(200, {"messageId": r["messageId"], "state": r["state"], "attempt": r["attempt"], "revision": r["revision"]})
        self.reply(404, {"error": "not_found"})

    do_GET = do_POST = do_PATCH = do_DELETE = do_PUT = handle_any


if __name__ == "__main__":
    if os.environ.get("GATEWAY_CERT"):
        secure = ThreadingHTTPServer(("127.0.0.1", 28701), Api)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(os.environ["GATEWAY_CERT"])
        secure.socket = context.wrap_socket(secure.socket, server_side=True)
        threading.Thread(target=secure.serve_forever, daemon=True).start()
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Api).serve_forever()

#!/usr/bin/env python3
"""Loopback substitutes for directory, object storage, models and payments."""
import base64
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import re
from pathlib import Path
import secrets
import subprocess
import sys
import threading
import time
from urllib.parse import parse_qs, unquote, urlencode, urlsplit
from uuid import uuid4

from metering import UsageReports

PEOPLE = {"alice": "owner", "bruno": "member", "chen": "billing",
          "dana": "developer", "eli": "admin", "fay": None}
CLIENT = "client_team_live"
WORKSPACE = "org_team_live"
SOLO_WORKSPACE = "org_team_live_solo"
PAYMENT_SECRET = "whsec_team_live"
# The scripted credit models: one that views images, one that does not.
CREDIT_MODELS = [
    {"id": f"scripted-{kind}", "label": f"Scripted {kind}", "contextWindowTokens": 200000,
     "maxOutputTokens": 8000, "inputMicrosPerMillion": 1000000, "outputMicrosPerMillion": 1000000,
     "priceVersion": "team-live", "images": images} for kind, images in (("text", False), ("vision", True))]
# The fixture chat-app workspace the owner connects (gate flow 10).
CHAT_APP = {"team": "TTEAMLIVE", "user": "UALICE", "bot": "UZUSEBOT", "channel": "CTEAMLIVE",
            "signing_secret": "team-live-chat-app"}


def b64(value):
    return base64.urlsafe_b64encode(value).decode().rstrip("=")


def user(person):
    return {"id": f"user_{person}", "email": f"{person}@example.test",
            "first_name": person.title(), "last_name": None, "email_verified": True}


def run(*command, **kwargs):
    return subprocess.check_output(command, **kwargs)


class Services:
    def __init__(self, origin, root, key):
        self.origin = origin
        self.root = root
        self.key = key
        modulus = run("openssl", "rsa", "-in", str(key), "-noout", "-modulus")
        self.jwk = {"kty": "RSA", "kid": "team-live", "alg": "RS256",
                    "n": b64(bytes.fromhex(modulus.decode().split("=")[1])), "e": "AQAB"}
        self.users = {user(p)["id"]: user(p) for p in PEOPLE}
        self.orgs = {WORKSPACE: {"id": WORKSPACE, "name": "Team Live"},
                     SOLO_WORKSPACE: {"id": SOLO_WORKSPACE, "name": "Dana’s solo workspace"}}
        self.members = {}
        for person, role in PEOPLE.items():
            if role and person != "bruno":
                self.add_member(WORKSPACE, user(person)["id"], role)
        self.add_member(SOLO_WORKSPACE, user("dana")["id"], "owner")
        self.invites = {}
        self.objects = {}
        self.meter = UsageReports(root / "computers")
        self.subscriptions = {}
        self.checkouts = {}
        self.customers = {}
        self.balance_transfers = {}
        self.plugin_codes = {}
        # Single sign-on: domains and connections by id, sessions by `sid`, and
        # the event feed the API copies sign-ins from.
        self.domains = {}
        self.published = []
        self.connections = {}
        self.sessions = {}
        self.events = []
        self.codes = {}
        self.outage = False
        self.limited = set()
        self.model_fault = {"mode": "ok", "left": 0}
        self.posts = 0
        self.tokens = {p: secrets.token_hex(24) for p in PEOPLE}
        self.lock = threading.Lock()
        self.snapshot = self.root / "directory-state.json"
        self.persistent = ("users", "orgs", "members", "invites", "tokens",
                           "subscriptions", "checkouts", "customers", "balance_transfers",
                           "domains", "published", "connections", "sessions", "events")
        if self.snapshot.exists():
            for key, value in json.loads(self.snapshot.read_text()).items():
                if key in self.persistent:
                    setattr(self, key, value)
            if "fay" not in self.tokens:
                self.users["user_fay"] = user("fay")
                self.tokens["fay"] = secrets.token_hex(24)
            for profile in self.users.values():
                profile.setdefault("email_verified", True)

    def save(self):
        temporary = self.snapshot.with_suffix(".tmp")
        temporary.write_text(json.dumps({key: getattr(self, key) for key in self.persistent}))
        temporary.replace(self.snapshot)

    def add_member(self, org, actor, role):
        row = {"id": f"om_{uuid4().hex}", "user_id": actor, "organization_id": org,
               "status": "active", "directory_managed": False, "role": {"slug": role}}
        self.members[row["id"]] = row
        return row

    def emit(self, kind, data):
        self.events.append({"id": f"event_{len(self.events):08d}", "event": kind, "data": data,
                            "created_at": datetime.now(timezone.utc).isoformat(timespec="milliseconds")})

    def start_session(self, person, method, organization=None):
        profile = self.users[f"user_{person}"]
        session = {"id": f"session_{uuid4().hex}", "user_id": profile["id"], "status": "active",
                   "auth_method": method, "organization_id": organization,
                   "created_at": datetime.now(timezone.utc).isoformat(timespec="milliseconds")}
        self.sessions[session["id"]] = session
        self.emit("session.created", {key: session[key] for key in ("id", "user_id", "organization_id")})
        return session

    def sign_in(self, person, session=None):
        """Tokens of one session; without one, the person's password session."""
        profile = self.users.get(f"user_{person}")
        if profile is None:
            return None
        if session is None:
            session = next((row for row in self.sessions.values() if row["user_id"] == profile["id"]
                            and row["auth_method"] == "password"), None) or self.start_session(person, "password")
        claims = {"sub": profile["id"], "iss": self.origin, "sid": session["id"],
                  "client_id": CLIENT, "exp": int(time.time()) + 3600}
        header = {"alg": "RS256", "typ": "JWT", "kid": "team-live"}
        payload = ".".join(b64(json.dumps(part).encode()) for part in (header, claims))
        signature = run("openssl", "dgst", "-sha256", "-sign", str(self.key),
                        input=payload.encode())
        return {"access_token": f"{payload}.{b64(signature)}",
                "refresh_token": f"{self.tokens[person]}~{session['id']}", "user": profile}

    def record(self, **row):
        with (self.root / "services.jsonl").open("a") as log:
            log.write(json.dumps(row) + "\n")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, status, data=None, kind="application/json", **headers):
        if status in (202, 204, 304):
            data = b""
        elif kind == "application/json":
            data = json.dumps(data).encode()
        elif isinstance(data, str):
            data = data.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def do_request(self):
        server = self.server.services
        method = self.command
        parsed = urlsplit(self.path)
        path = unquote(parsed.path)
        parts = path.strip("/").split("/")
        query = {key: values[0] for key, values in parse_qs(parsed.query).items()}
        content = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        body = {}
        if content and self.headers.get("Content-Type", "").startswith("application/json"):
            body = json.loads(content)
        elif content and self.headers.get("Content-Type", "").startswith("application/x-www-form-urlencoded"):
            body = {key: values[0] for key, values in parse_qs(content.decode()).items()}
        if path == "/fixture-models/v1/responses" and method == "POST":
            # Outside the lock: a stalled model must not stall the stack.
            return self.credit_model(server, body)
        with server.lock:
            self.dispatch(server, method, path, parts, query, body, content)
            if method in ("POST", "PATCH", "PUT", "DELETE") and parts[0] != "team-live-objects":
                server.save()

    def credit_model(self, server, body):
        """The hosted models' upstream: a Responses stream, or the fault set
        through `/fixture/model-fault` for the next turns' requests."""
        texts, images = [], 0
        for item in body["input"] if isinstance(body["input"], list) else [{"content": body["input"], "role": "user"}]:
            blocks = item.get("content") or []
            blocks = [{"text": blocks}] if isinstance(blocks, str) else blocks
            images += sum(block.get("type") == "input_image" for block in blocks)
            if item.get("role") == "user":
                texts.append("\n".join(block.get("text", "") for block in blocks))
        prompt = texts[-1] if texts else ""
        # A title or a summary asks without tools; faults are for turns.
        turn = bool(body.get("tools"))
        with server.lock:
            fault = server.model_fault
            mode = fault["mode"] if turn and fault["left"] > 0 else "ok"
            if mode != "ok":
                fault["left"] -= 1
            server.record(service="credit-model", prompt=prompt, model=body["model"], images=images,
                          turn=turn, fault=mode)
        if mode == "unavailable":
            return self.answer(502, {"error": {"code": "upstream_error", "message": "scripted failure"}})
        if mode == "stall":
            # Accepted, then nothing at all. The computer gives up after 90 s and
            # the gateway after 120 s; the computer's wait is divided by 20 here
            # (ZUSE_LOCAL_MODEL_WAIT_DIVISOR), so the gateway's is too. Holding
            # longer would keep the account's request slots as production never does.
            time.sleep(120 / 20)
            self.close_connection = True
            return None
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.close_connection = True
        try:
            if mode == "error":
                failure = {"type": "error", "error": {"code": "server_error", "message": "scripted failure"}}
                self.wfile.write(f"event: error\ndata: {json.dumps(failure)}\n\n".encode())
                return None
            if mode == "keepalive":
                for _ in range(120):
                    self.wfile.write(b": keepalive\n\n")
                    self.wfile.flush()
                    time.sleep(0.5)
                return None
            word = re.findall(r"single word: (\w+)", prompt)
            reply = f"{word[-1]} (answered by {body['model']})" if word else "Scripted credit model reply"
            if images:
                reply += f" I read {images} attached image{'s' if images != 1 else ''}."
            message = {"id": f"msg_{uuid4().hex}", "type": "message", "role": "assistant", "status": "completed",
                       "content": [{"type": "output_text", "text": reply, "annotations": []}]}
            answer = {"id": f"resp_{uuid4().hex}", "status": "completed", "model": body["model"],
                      "output": [message], "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}}
            for event in (
                    {"type": "response.created", "response": {**answer, "status": "in_progress", "output": []}},
                    {"type": "response.output_item.added", "output_index": 0,
                     "item": {**message, "status": "in_progress", "content": []}},
                    {"type": "response.output_text.delta", "output_index": 0, "content_index": 0,
                     "item_id": message["id"], "delta": reply},
                    {"type": "response.output_item.done", "output_index": 0, "item": message},
                    {"type": "response.completed", "response": answer}):
                self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
            self.wfile.flush()
        except OSError:
            pass  # The caller gave up on the stream.
        return None

    def chat_app(self, server, method, body, query):
        """The chat app's API, as far as a task started from a mention needs it."""
        send = self.answer
        given = {**query, **body}
        if method == "oauth.v2.access":
            return send(200, {"ok": True, "access_token": "chat-app-bot", "bot_user_id": CHAT_APP["bot"],
                              # The code carries the scopes the browser was asked to grant.
                              "scope": body.get("code"), "team": {"id": CHAT_APP["team"], "name": "Team Live"},
                              "authed_user": {"id": CHAT_APP["user"]}})
        server.record(service="chat-app", method=method, body=given)
        if method in ("chat.postMessage", "chat.update"):
            server.posts += 1
            return send(200, {"ok": True, "channel": given.get("channel"),
                              "ts": given.get("ts") or f"{int(time.time())}.{server.posts:06d}"})
        if method == "users.info":
            return send(200, {"ok": True, "user": {"id": given.get("user"), "real_name": "Alice",
                                                   "profile": {"display_name": "alice"}}})
        if method == "conversations.info":
            return send(200, {"ok": True, "channel": {"id": given.get("channel"), "name": "team-live"}})
        return send(200, {"ok": True, "messages": [], "members": [], "channels": [], "has_more": False})

    def dispatch(self, server, method, path, parts, query, body, content):
        send = self.answer
        get = method in ("GET", "HEAD")
        if path == "/health":
            return send(200, {"ok": True})
        if path == "/fixture/freeze-usage" and method == "POST":
            return send(200, {"timestampMs": server.meter.freeze()})
        if path == "/boxd/token" and method == "POST":
            if body.get("api_key") != "team-live-provider":
                return send(403, {})
            return send(200, {"token": "team-live-meter", "expires_at": int(time.time()) + 3600})
        if parts[:2] == ["boxd", "boxd.api.v1.BoxdApi"] and method == "POST":
            if self.headers.get("Authorization") != "Bearer team-live-meter":
                return send(403, {})
            try:
                report = server.meter.rpc(parts[-1], content)
            except (ValueError, IndexError, KeyError):
                return send(400, {"error": "invalid_usage_report_request"})
            return send(200, report, "application/grpc-web+proto")
        if path == f"/sso/jwks/{CLIENT}":
            return send(200, {"keys": [server.jwk]})
        if path.startswith("/fixture/sign-in/") and get:
            tokens = server.sign_in(parts[-1])
            return send(200 if tokens else 404, tokens)
        if path == "/user_management/authenticate":
            if body.get("grant_type") == "authorization_code":
                person, session = server.codes.pop(body.get("code"), (None, None))
            else:
                # A plain token (saved by an older run) is the password session.
                token, _, sid = (body.get("refresh_token") or "").partition("~")
                person = next((p for p, known in server.tokens.items() if known == token), None)
                session = sid or None
            row = server.sessions.get(session)
            if row and body.get("organization_id"):
                # Moving to another workspace rewrites the session here, so
                # nothing may take a session's current one for how it began.
                row["organization_id"] = body["organization_id"]
            tokens = server.sign_in(person, row)
            return send(200 if tokens else 401, tokens)
        if path == "/fixture/accept" and method == "POST":
            inv = server.invites.get(body.get("invitationId"))
            profile = server.users.get(body.get("userId"))
            member = self.accept_invitation(server, inv, profile)
            return send(200, member) if member else send(409, {"error": "invitation_invalid"})
        if path == "/user_management/authorize":
            return self.authorize(server, query)
        if parts[:2] == ["fixture", "sso"] and method == "POST":
            return self.sso_fixture(server, parts[-1], body)
        if parts[0] in ("organizations", "user_management", "organization_domains", "connections",
                        "portal", "events"):
            if self.headers.get("Authorization") != "Bearer sk_team_live_directory":
                return send(401, {"error": "directory_auth_required"})
            if server.outage and parts[0] == "connections":
                return send(503, {"error": "directory_unavailable"})
            if parts[0] == "organizations":
                return self.organizations(server, method, parts, body)
            if parts[0] != "user_management":
                return self.single_sign_on(server, method, parts, query, body)
            return self.directory(server, method, parts[1:], query, body)
        if parts[0] == "team-live-objects":
            if method == "PUT":
                if path in server.objects and self.headers.get("If-None-Match") == "*":
                    return send(412, b"", "application/octet-stream")
                server.objects[path] = content
                return send(200, b"", "application/octet-stream")
            if method == "DELETE":
                server.objects.pop(path, None)
                return send(204)
            return send(200, server.objects[path], "application/octet-stream") if path in server.objects else send(404, {})
        if path == "/v1/models" and method == "GET":
            if (self.headers.get("anthropic-version") != "2023-06-01"
                    or not self.headers.get("x-api-key", "").startswith("team-live-")):
                return send(401, {"type": "error", "error": {"type": "authentication_error"}})
            return send(200, {"data": [{"type": "model", "id": "claude-sonnet-4-6",
                                       "display_name": "Team Live model"}], "has_more": False})
        if path == "/fixture/model" and method == "POST":
            prompt = body["prompt"]
            key = body.get("connection", "")
            server.record(service="model", prompt=prompt, connection=key, turn=body.get("turn", True),
                          images=body.get("images", 0))
            if "live-limit-once" in prompt and key not in server.limited:
                server.limited.add(key)
                return send(429, {"resetsAt": int(time.time()) + 10})
            return send(200, {"reply": "Team Live deterministic reply",
                              "tool": body.get("tool") if "live-call-tool" in prompt else None})
        if path == "/fixture/model-fault" and method == "POST":
            server.model_fault = {"mode": body["mode"], "left": int(body.get("count", 1))}
            return send(200, server.model_fault)
        if parts[:2] == ["fixture-chat-app", "api"]:
            return self.chat_app(server, parts[-1], body, query)
        if parts[0] == "plugin" or path.startswith("/.well-known/oauth-"):
            return self.plugin(server, path, query, body)
        if path == "/fixture/subscriptions" and method == "POST":
            server.subscriptions[body["id"]] = body
            return send(200, {"id": body["id"]})
        if path == "/v1/prices/price_team_live_minutes":
            return send(200, {"id": parts[-1], "active": True, "currency": "usd",
                              "unit_amount": 100, "billing_scheme": "per_unit"})
        if path == "/v1/refunds":
            return send(200, {"data": [], "has_more": False})
        if path == "/v1/invoices" and method == "GET":
            return send(200, {"data": [], "has_more": False})
        if path == "/v1/customers" and method == "POST":
            owner = body.get("metadata[account_id]") or body.get("metadata[brokeboy_customer]")
            if not owner:
                return send(400, {"error": "missing_fixture_customer"})
            customer_id = "cus_team_live_" + owner.removeprefix("organization:")
            customer = server.customers.setdefault(customer_id, {
                "id": customer_id, "metadata": {"account_id": owner}, "currency": "usd", "balance": 0,
                "livemode": False})
            if body.get("metadata[brokeboy_customer]"):
                customer["metadata"].update(brokeboy_customer=owner, brokeboy_environment="test")
            return send(200, customer)
        if parts[:2] == ["v1", "customers"]:
            customer = server.customers.get(parts[2])
            if customer and parts[-1] == "balance_transactions" and method == "POST":
                key = self.headers["Idempotency-Key"]
                if key not in server.balance_transfers:
                    amount = int(body["amount"])
                    customer["balance"] = customer.get("balance", 0) + amount
                    server.balance_transfers[key] = {"id": "cbtxn_" + uuid4().hex, "amount": amount}
                return send(200, server.balance_transfers[key])
            return send(200 if customer else 404, customer)
        if parts[:2] == ["v1", "subscriptions"]:
            sub = server.subscriptions.get(parts[-1])
            return send(200 if sub else 404, sub)
        if path == "/v1/checkout/sessions" and method == "POST":
            session = "cs_team_live_" + uuid4().hex
            server.checkouts[session] = {"id": session, "url": f"{server.origin}/fixture/checkout/{session}", "request": body}
            return send(200, server.checkouts[session])
        if path.startswith("/fixture/checkout-complete/") and method == "POST":
            checkout = server.checkouts.get(parts[-1])
            if not checkout or checkout["request"]["mode"] != "payment":
                return send(404, {})
            request = checkout["request"]
            quantity = int(request["line_items[0][quantity]"])
            amount = quantity * 100
            checkout.update(mode="payment", payment_status="paid", currency="usd",
                            amount_total=amount, customer=request["customer"],
                            client_reference_id=request["client_reference_id"],
                            metadata={"purpose": request["metadata[purpose]"],
                                      "account_id": request["metadata[account_id]"]},
                            line_items={"has_more": False, "data": [
                                {"price": {"id": request["line_items[0][price]"]}, "quantity": quantity}]},
                            payment_intent={"status": "succeeded", "amount_received": amount,
                                "latest_charge": {"id": "ch_" + checkout["id"], "amount": amount,
                                    "amount_captured": amount, "currency": "usd", "disputed": False,
                                    "paid": True, "captured": True}})
            return send(200, {"id": checkout["id"]})
        if parts[:3] == ["v1", "checkout", "sessions"] or path.startswith("/fixture/checkout/"):
            checkout = server.checkouts.get(parts[-1])
            return send(200 if checkout else 404, checkout)
        return self.github(server, method, path, parts, query, body, content)

    def organizations(self, server, method, parts, body):
        send = self.answer
        if method == "POST" and len(parts) == 1:
            org = {"id": f"org_{uuid4().hex}", **body}
            server.orgs[org["id"]] = org
            return send(201, org)
        if method == "GET" and len(parts) == 3 and parts[1] == "external_id":
            org = next((o for o in server.orgs.values() if o.get("external_id") == parts[2]), None)
        elif method == "DELETE":
            server.orgs.pop(parts[-1], None)
            return send(204)
        else:
            org = server.orgs.get(parts[-1])
            if org is not None and method == "PUT":
                org["name"] = body["name"]
        if org is not None:
            org = {**org, "domains": [row for row in server.domains.values()
                                      if row["organization_id"] == org["id"]]}
        return send(200 if org else 404, org)

    def authorize(self, server, query):
        """The hosted sign-in page: pick who you are. With `organization_id`
        it is that workspace's identity provider, once its connection works."""
        send = self.answer
        organization = query.get("organization_id")
        connection = next((row for row in server.connections.values()
                           if row["organization_id"] == organization and row["state"] == "active"), None)
        if organization and not connection:
            return send(400, {"error": "connection_invalid"})
        person = query.get("account")
        if person not in PEOPLE:
            links = [f'<a href="?{urlencode({**query, "account": p})}">{p.title()}</a>' for p in PEOPLE]
            return send(200, " ".join(links), "text/html")
        callback = query["redirect_uri"]
        # The hosted app's own address in a walk-through resolves to this computer.
        if urlsplit(callback).hostname not in ("127.0.0.1", "app.example.test"):
            return send(400, {})
        kind = "sso" if organization else "password"
        server.emit(f"authentication.{kind}_succeeded", {
            "type": kind, "status": "succeeded", "user_id": f"user_{person}",
            "email": server.users[f"user_{person}"]["email"], "ip_address": self.client_address[0],
            "user_agent": self.headers.get("User-Agent"),
            **({"sso": {"organization_id": organization, "connection_id": connection["id"],
                        "session_id": "saml_session_" + uuid4().hex}} if organization else {})})
        # The provider's answer comes first, then the session it opens.
        session = server.start_session(person, kind, organization)
        code = uuid4().hex
        server.codes[code] = (person, session["id"])
        return send(302, {}, Location=callback + "?" + urlencode({"code": code, "state": query["state"]}))

    def sso_fixture(self, server, action, body):
        """What happens outside Zuse: an admin publishes the DNS record, or
        finishes the identity provider's setup pages."""
        if action == "publish":
            server.published.append(body["domain"])
            return self.answer(200, {})
        if action == "not-found":
            # The directory gave up looking for the record.
            for row in server.domains.values():
                if row["domain"] == body["domain"]:
                    row["state"] = "failed"
            return self.answer(200, {})
        if action == "outage":
            server.outage = body["on"]
            return self.answer(200, {})
        if action == "connect":
            row = {"id": "conn_" + uuid4().hex, "organization_id": body["organization"],
                   "connection_type": "OktaSAML", "name": "Okta", "state": body.get("state", "active")}
            server.connections = {key: old for key, old in server.connections.items()
                                  if old["organization_id"] != row["organization_id"]}
            server.connections[row["id"]] = row
            if row["state"] == "active":
                server.emit("connection.activated", row)
            return self.answer(200, row)
        if action == "refused":
            server.emit("authentication.password_failed", {
                "type": "password", "status": "failed", "user_id": None, "email": body["email"],
                "ip_address": "127.0.0.1", "user_agent": self.headers.get("User-Agent"),
                "error": {"code": "invalid_credentials", "message": "Wrong password"}})
            return self.answer(200, {})
        return self.answer(404, {})

    def single_sign_on(self, server, method, parts, query, body):
        send = self.answer
        listed = lambda rows: send(200, {"object": "list", "data": rows, "list_metadata": {"after": None}})
        if parts == ["connections"] and method == "GET":
            return listed([row for row in server.connections.values()
                           if row["organization_id"] == query.get("organization_id")])
        if parts == ["portal", "generate_link"] and method == "POST":
            if body.get("intent") != "sso" or body.get("organization") not in server.orgs:
                return send(422, {})
            return send(201, {"link": "https://setup.example.test/portal/" + uuid4().hex})
        if parts == ["events"] and method == "GET":
            after = query.get("after")
            kinds = parse_qs(urlsplit(self.path).query).get("events", [])
            start = datetime.fromisoformat(query["range_start"].replace("Z", "+00:00")) if "range_start" in query else None
            return listed([row for row in server.events
                           if row["event"] in kinds and (not after or row["id"] > after)
                           and (not start or datetime.fromisoformat(row["created_at"]) >= start)][:100])
        if parts == ["organization_domains"] and method == "POST":
            if any(row["domain"] == body["domain"] for row in server.domains.values()):
                return send(409, {"error": "domain_already_exists"})
            row = {"id": "org_domain_" + uuid4().hex, "organization_id": body["organization_id"],
                   "domain": body["domain"], "state": "pending", "verification_strategy": "dns",
                   "verification_prefix": "workos-verification", "verification_token": secrets.token_urlsafe(18)}
            server.domains[row["id"]] = row
            return send(201, row)
        row = server.domains.get(parts[1]) if parts[0] == "organization_domains" and len(parts) > 1 else None
        if row is None:
            return send(404, {})
        if method == "DELETE":
            server.domains.pop(row["id"])
            return send(204)
        if method == "POST" and parts[2:] == ["verify"]:
            row["state"] = "verified" if row["domain"] in server.published else "pending"
        return send(200, row)

    def accept_invitation(self, server, invitation, profile):
        if (not invitation or not profile or invitation["state"] != "pending"
                or invitation["email"].lower() != profile["email"].lower()
                or datetime.fromisoformat(invitation["expires_at"]) <= datetime.now(timezone.utc)):
            return None
        invitation.update(state="accepted", accepted_user_id=profile["id"])
        org = invitation["organization_id"]
        existing = next((row for row in server.members.values()
                         if row["organization_id"] == org and row["user_id"] == profile["id"]
                         and row["status"] == "active"), None)
        return existing or server.add_member(org, profile["id"], invitation["role_slug"])

    def directory(self, server, method, parts, query, body):
        send = self.answer
        resource, *rest = parts
        if resource == "users" and rest[1:] == ["sessions"] and method == "GET":
            rows = [row for row in server.sessions.values() if row["user_id"] == rest[0]]
            return send(200, {"data": rows, "list_metadata": {"after": None}})
        records = {"users": server.users, "organization_memberships": server.members,
                   "invitations": server.invites}.get(resource)
        if records is None:
            return send(404, {})
        if method == "GET" and not rest:
            values = [row for row in records.values()
                      if all(row.get(key) == val for key, val in query.items()
                             if key in ("user_id", "organization_id"))
                      and ("email" not in query or row["email"].lower() == query["email"].lower())]
            return send(200, {"data": values, "list_metadata": {"after": None}})
        if method == "GET":
            value = records.get(rest[0])
            return send(200 if value else 404, value)
        if method == "POST" and resource == "organization_memberships" and not rest:
            return send(201, server.add_member(body["organization_id"], body["user_id"], body["role_slug"]))
        if method == "POST" and resource == "invitations" and not rest:
            invitation = {"id": "inv_" + uuid4().hex, "state": "pending", **body,
                          "token": secrets.token_urlsafe(24),
                          "expires_at": (datetime.now(timezone.utc) + timedelta(days=7)).isoformat()}
            records[invitation["id"]] = invitation
            return send(201, invitation)
        if rest and rest[0] in records:
            row = records[rest[0]]
            if method == "DELETE":
                records.pop(rest[0])
                return send(204)
            if rest[1:] == ["accept"] and resource == "invitations":
                profile = next((p for p in server.users.values()
                                if p["email"].lower() == row["email"].lower()), None)
                if not self.accept_invitation(server, row, profile):
                    return send(409, {"error": "invitation_invalid"})
            elif rest[1:] == ["revoke"]:
                if row["state"] != "pending":
                    return send(409, {"error": "invitation_invalid"})
                row["state"] = "revoked"
            elif rest[1:] == ["resend"]:
                if row["state"] != "pending":
                    return send(409, {"error": "invitation_invalid"})
                row["resent_at"] = datetime.now(timezone.utc).isoformat()
            elif "role_slug" in body:
                row["role"] = {"slug": body["role_slug"]}
            return send(200, row)
        return send(404, {})

    def plugin(self, server, path, query, body):
        send = self.answer
        base = server.origin
        if path.startswith("/.well-known/oauth-protected-resource"):
            return send(200, {"resource": base + "/plugin/mcp", "authorization_servers": [base]})
        if path.startswith("/.well-known/oauth-authorization-server"):
            return send(200, {"issuer": base, "authorization_endpoint": base + "/plugin/authorize",
                              "token_endpoint": base + "/plugin/token",
                              "registration_endpoint": base + "/plugin/register",
                              "code_challenge_methods_supported": ["S256"],
                              "response_types_supported": ["code"],
                              "token_endpoint_auth_methods_supported": ["none"]})
        if path == "/plugin/register":
            return send(201, {**body, "client_id": "team-live-plugin"})
        if path == "/plugin/authorize":
            if query.get("account") not in ("alice", "bruno"):
                links = [f'<a href="?{urlencode({**query, "account": p})}">{p.title()}</a>'
                         for p in ("alice", "bruno")]
                return send(200, " ".join(links), "text/html")
            code = uuid4().hex
            server.plugin_codes[code] = query["account"]
            callback = query["redirect_uri"]
            if urlsplit(callback).hostname != "127.0.0.1":
                return send(400, {})
            return send(302, {}, Location=callback + "?" + urlencode({"code": code, "state": query["state"]}))
        if path == "/plugin/token":
            person = server.plugin_codes.pop(body.get("code"), None)
            if person is None:
                return send(400, {"error": "invalid_grant"})
            return send(200, {"access_token": f"plugin-{person}", "token_type": "Bearer"})
        if path != "/plugin/mcp":
            return send(404, {})
        who = self.headers.get("Authorization", "").removeprefix("Bearer plugin-")
        if who not in ("alice", "bruno"):
            return send(401, {}, WWW_Authenticate=f'Bearer resource_metadata="{base}/.well-known/oauth-protected-resource"')
        method = body.get("method")
        if method == "initialize":
            result = {"protocolVersion": "2025-03-26", "capabilities": {"tools": {}},
                      "serverInfo": {"name": "Team Live Plugin", "version": "1"}}
        elif method == "tools/list":
            result = {"tools": [{"name": "whoami", "description": "Return the plugin account",
                                 "inputSchema": {"type": "object", "properties": {}}}]}
        elif method == "tools/call":
            server.record(service="plugin", account=who, tool=body["params"]["name"])
            result = {"content": [{"type": "text", "text": f"Plugin account: {who}"}]}
        else:
            return send(202, {})
        return send(200, {"jsonrpc": "2.0", "id": body.get("id"), "result": result})

    def github(self, server, method, path, parts, query, body, content):
        send = self.answer
        token = self.headers.get("Authorization", "").removeprefix("Bearer ")
        if path == "/login/oauth/authorize":
            if query.get("account") not in PEOPLE:
                links = [f'<a href="?{urlencode({**query, "account": p})}">{p.title()}</a>' for p in PEOPLE]
                return send(200, " ".join(links), "text/html")
            callback = query["redirect_uri"]
            if urlsplit(callback).hostname != "127.0.0.1":
                return send(400, {})
            return send(302, {}, Location=callback + "?" + urlencode({
                "code": query["account"], "state": query["state"]}))
        if path == "/login/oauth/access_token":
            person = body.get("code")
            if person not in PEOPLE:
                return send(400, {"error": "bad_verification_code"})
            return send(200, {"access_token": f"github-{person}", "token_type": "bearer"})
        if path == "/user" and token.startswith("github-"):
            person = token.removeprefix("github-")
            return send(200, {"id": list(PEOPLE).index(person) + 101, "login": person})
        installation = {"id": 9, "account": {"id": 81, "login": "team-live", "type": "Organization"},
                        "repository_selection": "all", "suspended_at": None, "app_id": 817}
        repository = {"id": 77, "full_name": "team-live/test", "name": "test",
                      "permissions": {"push": True, "pull": True, "admin": True}, "private": False,
                      "default_branch": "main", "owner": {"id": 81, "login": "team-live"}}
        if path == "/user/installations":
            return send(200, {"total_count": 1, "installations": [installation]})
        if path == "/app/installations/9":
            return send(200, installation)
        if path == "/user/installations/9/repositories":
            return send(200, {"total_count": 1, "repositories": [repository]})
        if path == "/user/memberships/orgs/team-live":
            return send(200, {"state": "active", "role": "admin"})
        if path == "/repos/team-live/test":
            return send(200, repository)
        if path == "/repos/team-live/test/commits/main":
            return send(200, {"sha": (server.root / "repo-head").read_text().strip()})
        if path in ("/repos/team-live/test/pulls", "/repos/team-live/test/pulls/1"):
            fork = {"fork": True, "full_name": "bruno/test", "id": 201}
            pull = {"number": 1, "state": "open", "draft": False, "maintainer_can_modify": True,
                    "title": "Team Live fixture PR", "html_url": "https://github.com/team-live/test/pull/1",
                    "base": {"ref": "main", "repo": repository},
                    "head": {"ref": "fixture-pr", "repo": fork,
                             "sha": (server.root / "repo-head").read_text().strip()}}
            return send(200, [pull] if path.endswith("/pulls") else pull)
        if path == "/repos/team-live/test/forks" and method == "POST":
            actor = token.removeprefix("github-")
            if token == actor or actor not in PEOPLE:
                return send(403, {})
            fork = server.root / f"fork-{actor}.git"
            if not fork.exists():
                run("/usr/bin/git", "clone", "--bare", str(server.root / "repo.git"), str(fork),
                    stderr=subprocess.DEVNULL)
            server.record(service="github", method=method, path=path, token=token)
            return send(202, {**repository, "id": list(PEOPLE).index(actor) + 200,
                              "full_name": f"{actor}/test", "fork": True, "parent": repository,
                              "owner": {"id": list(PEOPLE).index(actor) + 101, "login": actor}})
        if path.startswith("/git/"):
            route, _, resource = path[len("/git/"):].partition(".git/")
            owner, _, name = route.partition("/")
            repo = "repo.git" if owner == "team-live" else f"fork-{owner}.git"
            if (name != "test" or (owner != "team-live" and owner not in PEOPLE)
                    or ".." in resource.split("/") or not (server.root / repo).is_dir()):
                return send(404, {})
            receive = resource == "git-receive-pack" or query.get("service") == "git-receive-pack"
            auth = self.headers.get("Authorization", "")
            if auth.startswith("Basic "):
                try:
                    _, _, token = base64.b64decode(auth[6:], validate=True).decode().partition(":")
                except (ValueError, UnicodeError):
                    return send(400, {})
            if receive:
                server.record(service="fork-push", method=method, path=path,
                              token=token if token in {f"github-{p}" for p in PEOPLE} else "")
                if owner not in PEOPLE or token != f"github-{owner}":
                    return send(401, {}, WWW_Authenticate='Basic realm="Team Live"')
            git_backend = Path(run("/usr/bin/git", "--exec-path").decode().strip()) / "git-http-backend"
            response = run(str(git_backend), input=content, env={
                "PATH": "/usr/bin:/bin", "GIT_PROJECT_ROOT": str(server.root),
                "GIT_HTTP_EXPORT_ALL": "1", "PATH_INFO": f"/{repo}/{resource}",
                "REMOTE_USER": owner if receive else "",
                "REQUEST_METHOD": method, "QUERY_STRING": urlsplit(self.path).query,
                "CONTENT_TYPE": self.headers.get("Content-Type", ""),
                "CONTENT_LENGTH": str(len(content)),
                "HTTP_GIT_PROTOCOL": self.headers.get("Git-Protocol", ""),
            })
            raw_headers, _, payload = response.partition(b"\r\n\r\n")
            fields = dict(line.decode().split(": ", 1) for line in raw_headers.split(b"\r\n"))
            status = int(fields.pop("Status", "200").split()[0])
            return send(status, payload, fields.pop("Content-Type", "application/octet-stream"), **fields)
        if path == "/applications/team-live/token/scoped":
            return send(200, {"token": token or "github-observed",
                              "expires_at": "2035-01-01T00:00:00Z"})
        if parts[:2] == ["app", "installations"] and parts[-1] == "access_tokens":
            return send(201, {"token": "github-installation", "expires_at": "2035-01-01T00:00:00Z"})
        if parts[0] == "repos" and (method in ("PUT", "PATCH") or parts[-1] in ("refs", "forks")):
            server.record(service="github", method=method, path=path, token=token)
            return send(201, {"ref": body.get("ref"), "object": {"sha": body.get("sha")}})
        server.record(service="unhandled", method=method, path=path)
        return send(404, {"error": "fixture_route_not_found"})

    do_GET = do_HEAD = do_POST = do_PATCH = do_PUT = do_DELETE = do_request


if __name__ == "__main__":
    port, directory = int(sys.argv[1]), Path(sys.argv[2])
    # A full backlog drops connections, and the caller only tries again a second later.
    ThreadingHTTPServer.request_queue_size = 128
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.services = Services(f"http://127.0.0.1:{port}", directory, directory / "directory.pem")
    server.serve_forever()

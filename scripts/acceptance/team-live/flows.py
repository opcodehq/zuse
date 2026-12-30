#!/usr/bin/env python3
"""Run the desktop gate's flows against the loopback stack (scripts/fast-flows.sh).

Starts the stack, gives the fixture owner what the flows expect (a plan, a
connected agent and a Cloud project, personally and in the fixture team),
writes the gate's local target, runs each flow as its own test and reports a
result and a wall time per flow. A pass here is a script-level check on a
scripted model and a local process standing in for a cloud computer; it is
never "verified" in the sense of AGENTS.md.
"""
import argparse
import hashlib
import hmac
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import subprocess
import sys
import threading
import time
from urllib.error import HTTPError
from urllib.parse import parse_qs, quote, urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import checks  # noqa: E402
import computer  # noqa: E402
import evidence  # noqa: E402
from launch import (API, BIN, DIRECTORY, GUEST, PORT, PROFILE, ROOT, STATE, database_running,  # noqa: E402
                    prepare_database, stop_database, wait_http)
from services import CHAT_APP, WORKSPACE  # noqa: E402

OWNER = "alice"
UI = ROOT / "crates/ui"
FLOWS = {
    1: "flow_1_new_intern_on_cloud",
    2: "flow_2_new_cloud_chat",
    3: "flow_3_cloud_chat_reconnects",
    4: "flow_4_slack_settings",
    5: "flow_5_agent_accounts",
    6: "flow_6_intern_kickoff_and_question",
    7: "flow_7_intern_worker_thread",
    8: "flow_8_team_chat_stays_connected",
    9: "flow_9_deploy_shows_no_reconnect",
    10: "flow_10_slack_started_chat",
    11: "flow_11_team_intern",
    12: "flow_12_cloud_chat_model_change",
    13: "flow_13_intern_model_change",
    14: "flow_14_steer_running_turn",
    15: "flow_15_intern_answer_while_asleep",
    16: "flow_16_models_while_asleep",
    17: "flow_17_queue_send_next_once",
    18: "flow_18_runtime_killed_mid_turn",
    19: "flow_19_model_stops_responding",
    20: "flow_20_image_on_text_only_model",
    21: "flow_21_connection_drops_mid_turn",
    22: "flow_22_runtime_killed_as_chat_starts",
    23: "flow_23_click_a_questions_option",
    24: "flow_24_intern_threads_on_two_models",
    25: "flow_25_message_after_stop",
    26: "flow_26_stop_with_a_message_waiting",
    27: "flow_27_database_traffic",
    28: "flow_28_stop_cuts_the_credit_request",
}
# A flow number followed by this runs it on computers that sleep without their
# memory: asleep, they are off, and wake from their disk.
DISK_SLEEP = "-disk"
# What every pull request runs.
DEFAULT = (*(str(flow) for flow in FLOWS), f"15{DISK_SLEEP}")
# Seconds a flow takes, to share the flows out over parallel stacks; a flow not
# listed takes about 20. Only the balance depends on these.
SECONDS = {"8": 130, "9": 130, "15-disk": 80, "7": 85, "15": 80, "18": 75, "19": 36, "17": 30, "27": 170}
# Product defects a flow finds here, by flow as named on the command line: the
# step that fails and where the finding is written down. Reported as KNOWN
# FAILURE, never as passed; a different failure, or a pass, fails the run.
KNOWN_FAILURES: dict[str, tuple[str, str]] = {}
PASSED = "DESKTOP RELEASE GATE PASSED"
SKIPPED = "DESKTOP RELEASE GATE SKIPPED"
KNOWN = "DESKTOP RELEASE GATE KNOWN FAILURE"
INFRA = "DESKTOP RELEASE GATE INFRA FAILURE"


def must(name, response, wanted=(200, 201, 202)):
    status, body = response
    if status not in wanted:
        raise RuntimeError(f"seeding the local stack: {name} answered {status}: {str(body)[:300]}")
    return body


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_, **__):
        return None


def browser(url, form=None, headers=None):
    """One request the way a browser tab makes it: no redirect followed."""
    request = Request(url, urlencode(form).encode() if form else None, headers or {})
    try:
        response = build_opener(NoRedirect).open(request, timeout=20)
    except HTTPError as error:
        response = error
    with response:
        return response.status, response.headers, response.read().decode(errors="replace")


def connect_github(scope):
    """Connect the owner's GitHub in `scope`, as the app and a browser tab do
    together: the app starts it, the tab signs in to the fixture GitHub and
    picks its one installation, and the app enters the code the tab shows."""
    def state():
        return must("GitHub status", checks.as_person(
            OWNER, f"/v1/cloud/github/status?operationId={operation}", scope=scope))
    catalog = must("GitHub", checks.as_person(OWNER, "/v1/cloud/github", scope=scope))
    if catalog.get("connectionState") == "connected":
        # A further workspace attaches the installation the owner's GitHub
        # identity already proved; no second sign-in to GitHub.
        if not catalog.get("installations"):
            must("GitHub installation", checks.as_person(
                OWNER, "/v1/cloud/github/existing", "POST", {"installationId": 9}, scope=scope))
        return
    begun = must("GitHub connect", checks.as_person(OWNER, "/v1/cloud/github/install", "POST", {}, scope=scope))
    operation = begun["operationId"]
    _, headers, _ = browser(begun["url"])
    cookie = re.search(r"__Host-zuse-github=([^;]+)", headers.get("Set-Cookie") or "")
    if not cookie or not headers.get("Location"):
        raise RuntimeError("seeding the local stack: the GitHub connect link did not start a browser session")
    tab = {"Cookie": f"__Host-zuse-github={cookie.group(1)}", "Origin": API}
    _, headers, _ = browser(headers["Location"] + f"&account={OWNER}")
    callback = headers["Location"]
    token = parse_qs(urlsplit(callback).query)["state"][0]
    browser(callback, headers=tab)
    _, _, page = browser(f"{API}/v1/cloud/github/browser/select",
                         {"state": token, "installationId": "9"}, tab)
    if state()["state"] == "confirming":
        text = re.sub(r"<style.*?</style>|<[^>]+>", " ", page, flags=re.S)
        code = re.search(r"\b[A-Z0-9]{4}-[A-Z0-9]{4}\b", text)
        if not code:
            raise RuntimeError("seeding the local stack: the GitHub page showed no confirmation code")
        must("GitHub confirm", checks.as_person(OWNER, "/v1/cloud/github/confirm", "POST", {
            "operationId": operation, "confirmationCode": code.group(0)}, scope=scope), (204,))
    for _ in range(100):
        now = state()
        if now["state"] == "selecting":
            must("GitHub select", checks.as_person(OWNER, "/v1/cloud/github/select", "POST", {
                "operationId": operation, "installationId": 9}, scope=scope), (204,))
        elif now["state"] in ("connected", "complete", "completed"):
            return
        elif now["state"] in ("failed", "expired", "cancelled"):
            break
        time.sleep(0.2)
    raise RuntimeError(f"seeding the local stack: GitHub never connected: {state()}")


def seed_scope(scope, key):
    """A plan, a connected agent and a Cloud project for the owner in `scope`
    (None: the personal account). Every call is idempotent."""
    owner = scope or f"user_{OWNER}"
    # In the fixture team only Chen (billing) may buy the plan.
    payer = "chen" if scope else OWNER
    summary = checks.as_person(payer, "/v1/cloud/billing/summary", scope=scope)
    if summary[0] != 200:
        must("checkout", checks.as_person(payer, "/v1/billing/checkout", "POST",
                                          {"offerId": "cloud-starter-v1" if scope else "cloud-starter-trial-v1"},
                                          scope=scope))
        for invoice in (False, True):
            must("subscription", checks.payment("active", owner=owner, invoice=invoice))
        must("plan", checks.as_person(payer, "/v1/cloud/billing/summary", scope=scope))
    agents = must("agents", checks.as_person(OWNER, "/v1/cloud/agents", scope=scope))
    if not any(row["state"] == "connected" for row in agents["connections"]):
        must("agent connection", checks.as_person(OWNER, "/v1/cloud/agents/configure", "POST", {
            "agent": "claude", "method": "api-key", "secret": f"team-live-{OWNER}",
            "idempotencyKey": f"fast-flows-agent-{key}"}, scope=scope))
        for _ in range(100):
            agents = must("agents", checks.as_person(OWNER, "/v1/cloud/agents", scope=scope))
            if any(row["state"] == "connected" for row in agents["connections"]):
                break
            time.sleep(0.2)
        else:
            raise RuntimeError(f"seeding the local stack: the agent never connected: {agents}")
    connect_github(scope)
    projects = must("projects", checks.as_person(OWNER, "/v1/cloud/projects", scope=scope))["projects"]
    if not projects:
        projects = [must("project", checks.as_person(OWNER, "/v1/cloud/projects", "POST", {
            "repositoryUrl": "https://github.com/team-live/test", "defaultBranch": "main",
            "visibility": "public", "displayName": "Fast flows",
            "idempotencyKey": f"fast-flows-project-{key}"}, scope=scope))]
    project = projects[0]["projectId"]
    context = must("launch context", checks.as_person(OWNER, "/v1/cloud/context", scope=scope))
    row = next((row for row in context["projects"] if row["projectId"] == project), {})
    if row.get("canCreate") is False:
        raise RuntimeError(f"seeding the local stack: the project cannot start a chat: {row}")
    return project


def connect_chat_app(project):
    """Connect the fixture chat-app workspace to the owner's personal account,
    as Settings and a browser tab do together."""
    if must("chat app", checks.as_person(OWNER, "/v1/cloud/slack", scope=None))["connections"]:
        return
    begun = must("chat app connect", checks.as_person(OWNER, "/v1/cloud/slack/connect", "POST", {
        "workspaceId": "personal", "projectId": project, "agent": "claude-code", "model": ""}, scope=None))
    # The link is HTTPS, which loopback has not: the tab goes in over HTTP.
    link = urlsplit(begun["url"])
    state = parse_qs(link.query)["state"][0]
    _, headers, _ = browser(f"{API}{link.path}?{link.query}")
    cookie = (headers.get("Set-Cookie") or "").split(";")[0]
    status, headers, _ = browser(f"{API}/slack/oauth/authorize", {"state": state},
                                 {"Cookie": cookie, "Origin": f"https://{link.netloc}"})
    if status != 303:
        raise RuntimeError(f"seeding the local stack: the chat app's sign-in answered {status}")
    scopes = parse_qs(urlsplit(headers["Location"]).query)["scope"][0]
    browser(f"{API}/slack/oauth/callback?state={state}&code={quote(scopes)}", headers={"Cookie": cookie})
    pending = must("chat app", checks.as_person(OWNER, "/v1/cloud/slack", scope=None))["pending"]
    if not pending:
        raise RuntimeError("seeding the local stack: the chat app's sign-in never waited for the owner")
    must("chat app confirm", checks.as_person(OWNER, "/v1/cloud/slack/confirm", "POST", {
        "pendingId": pending[0]["pendingId"], "accept": True}, scope=None))


def chat_event(nonce, thread=None):
    """Sign and deliver an @mention of the bot, as the chat app would; prints
    where it was posted. The same event as desktop-release-gate/staging-access.py."""
    now = time.time()
    ts = f"{now:.6f}"
    event = {"type": "app_mention", "user": CHAT_APP["user"], "channel": CHAT_APP["channel"],
             "text": f"<@{CHAT_APP['bot']}> Release gate {nonce}: reply with one short sentence. Use no tools.",
             "ts": ts, "event_ts": ts, **({"thread_ts": thread} if thread else {})}
    body = json.dumps({
        "team_id": CHAT_APP["team"], "api_app_id": "", "event": event, "type": "event_callback",
        "event_id": f"EvGate{re.sub('[-.]', '', nonce)}", "event_time": int(now),
        "authorizations": [{"team_id": CHAT_APP["team"], "user_id": CHAT_APP["bot"], "is_bot": True}],
    }).encode()
    signature = hmac.new(CHAT_APP["signing_secret"].encode(), f"v0:{int(now)}:".encode() + body, hashlib.sha256)
    with build_opener().open(Request(f"{API}/slack/events", body, {
            "Content-Type": "application/json", "X-Slack-Request-Timestamp": str(int(now)),
            "X-Slack-Signature": f"v0={signature.hexdigest()}"}), timeout=20) as response:
        response.read()
    print(json.dumps({"channel": CHAT_APP["channel"], "ts": ts}))


def write_target(disk_sleep):
    personal = seed_scope(None, "personal")
    connect_chat_app(personal)
    try:
        team = seed_scope(WORKSPACE, "team")
    except RuntimeError as error:
        # The team flows then fail naming their project; the rest still run.
        print(f"warning: the fixture team is not ready: {error}", flush=True)
        team = "project_team_not_seeded"
    python = shlex.quote(sys.executable)
    script = shlex.quote(str(Path(__file__).resolve()))
    target = {
        "name": "local",
        "api": API,
        "owner": f"user_{OWNER}",
        "project": personal,
        "teamOrg": WORKSPACE,
        "teamProject": team,
        "teamChat": True,
        "creditModels": True,
        "stopsJoinedMessages": stops_joined_messages(),
        "knownFailures": {flow.removesuffix(DISK_SLEEP): {"step": step, "reference": reference}
                          for flow, (step, reference) in KNOWN_FAILURES.items()
                          if flow.endswith(DISK_SLEEP) == disk_sleep},
        "tokenCommand": f"{python} {script} token",
        "restartApiCommand": f"{python} {script} restart-api",
        "chatEventCommand": f"{python} {script} chat-event",
        "faultCommand": f"{python} {script} fault",
    }
    path = STATE / "gate-target.json"
    path.write_text(json.dumps(target, indent=2) + "\n")
    return path


def token():
    print(checks.json_http(f"{DIRECTORY}/fixture/sign-in/{OWNER}")["access_token"])


def launcher_pid():
    return int((STATE / "launcher.pid").read_text())


def restart_api():
    """Ask the stack's supervisor to restart the API, and wait for it."""
    before = (STATE / "api.restarts").read_text() if (STATE / "api.restarts").exists() else "0"
    os.kill(launcher_pid(), signal.SIGUSR1)
    for _ in range(300):
        now = (STATE / "api.restarts").read_text() if (STATE / "api.restarts").exists() else "0"
        if now != before:
            break
        time.sleep(0.1)
    else:
        raise SystemExit("the stack never restarted its API")
    wait_http(f"{API}/readyz")
    print("restarted")


def start_stack(disk_sleep=False):
    shutil.rmtree(STATE / "red", ignore_errors=True)  # where the run before kept its red flows
    log = (STATE / "launch.out").open("w")
    env = {**os.environ, "ZUSE_TEAM_LIVE_SLEEP": "disk" if disk_sleep else "memory"}
    process = subprocess.Popen([sys.executable, str(HERE / "launch.py"), "--no-build", "--api-only"],
                               cwd=ROOT, env=env, stdin=subprocess.DEVNULL, stdout=log,
                               stderr=subprocess.STDOUT, start_new_session=True)
    (STATE / "launcher.pid").write_text(str(process.pid))
    deadline = time.time() + 180
    while "Loopback API ready" not in (STATE / "launch.out").read_text():
        if process.poll() is not None or time.time() > deadline:
            raise SystemExit("the local stack did not start:\n" + (STATE / "launch.out").read_text()[-3000:])
        time.sleep(0.2)
    return process


def stop_stack(process):
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)


def cargo(*extra):
    return ["cargo", "test", "--locked", "--profile", PROFILE, "-p", "zuse-ui",
            "--features", "release-gate,zuse-engine/local-acceptance", "--lib", *extra]


def test_binary():
    """Where cargo put the gate's tests: a flow runs it directly, so parallel
    stacks never wait for each other's cargo and its warnings stay out."""
    if gate := os.environ.get("ZUSE_FAST_FLOWS_GATE"):  # a released app's: scripts/fast-flows-legacy-0.29.4.sh
        return gate
    built = subprocess.run(cargo("--no-run", "--message-format=json"), cwd=ROOT, check=True,
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True).stdout
    found = [message["executable"] for message in map(json.loads, built.splitlines())
             if message.get("reason") == "compiler-artifact" and message.get("executable")
             and message["profile"]["test"]]
    if len(found) != 1:
        raise SystemExit(f"expected one gate test binary, cargo named {found}")
    return found[0]


def gate_environment(target):
    harness = STATE / "harness"
    return {
        **os.environ,
        "ZUSE_GATE_TARGET": "local",
        "ZUSE_GATE_LOCAL_TARGET": str(target),
        "ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP": "1",
        "ZUSE_LOCAL_DIRECTORY_ORIGIN": DIRECTORY,
        "ZUSE_WORKOS_CLIENT_ID": "client_team_live",
        "PATH": f"{harness}:{os.environ['PATH']}",
        "NO_PROXY": "127.0.0.1", "HTTP_PROXY": "http://127.0.0.1:1", "HTTPS_PROXY": "http://127.0.0.1:1",
        "DO_NOT_TRACK": "1",
        # A failed flow keeps what it stood on, at the moment it fails.
        "ZUSE_GATE_EVIDENCE_DIR": str(STATE / "evidence"),
        "ZUSE_GATE_EVIDENCE_HOOK": str(HERE / "evidence.py"),
        # As cargo runs a test.
        "CARGO_MANIFEST_DIR": str(UI),
    }


def keep_runtime_logs(done):
    """A deleted computer takes its folder with it: keep each runtime's log
    beside the flow logs, where a failed run is read."""
    kept = STATE / "runtime-logs"
    kept.mkdir(exist_ok=True)
    while True:
        finished = done.wait(1)
        for log in (STATE / "computers").glob("*/runtime.log"):
            try:
                shutil.copyfile(log, kept / f"{log.parent.name}.log")
            except OSError:
                pass
        if finished:
            return


# What a runtime logs when, starting, it stops the agents in the slice its
# host keeps them in. A stack's computers share one host: there, that is one
# computer stopping every other computer's agents (2026-12-23: flows 6, 13
# and 15 lost an Intern's question, or the reply to its answer, to this).
SWEPT = "stopped agent work a previous runtime left running"


def swept():
    """The computers of this stack that stopped agents outside themselves."""
    return {log.stem for log in (STATE / "runtime-logs").glob("*.log")
            if SWEPT in log.read_text(errors="replace")}


# How a worker thread's first prompt starts in the scripted model's log.
DELEGATED = '"[Delegated by cloud workspace '


def worker_runs():
    """How many worker threads' turns the scripted model has run."""
    log = STATE / "model-wire.log"
    return sum(" < user " in line and DELEGATED in line
               for line in log.read_text(errors="replace").splitlines()) if log.exists() else 0


# The flows in which a message joins a running turn, and nobody presses Stop.
JOINS = ("11", "14", "17")
# MSG-30: a computer up to 0.29.4 records a message as stopped
# (`cancelled / turn-interrupted`) when another one joins its turn, though its
# work goes on and is answered. The first release after 0.29.4 names this
# capability and no longer does it. Nothing else is excused on older ones.
KEEPS_JOINED_MESSAGES = "rust-message-lifecycle-v1"
JOINED_AS_STOPPED = "cancelled turn-interrupted"
# Where it shows every time: ten runs each on 0.28.0 and 0.29.3, two or three
# messages a run. A run without it is red, so that the exception can't outlive it.
ALWAYS_STOPS = ("14", "17")


def stops_joined_messages():
    """Whether this stack's computers run software that has the fault MSG-30."""
    named = subprocess.run([str(GUEST), "bootstrap-capabilities"], capture_output=True, text=True, check=True)
    return KEEPS_JOINED_MESSAGES not in json.loads(named.stdout)


def server_log():
    log = STATE / "api.log"
    return log.stat().st_size if log.exists() else 0


def unfinished(since, flow):
    """The messages started since `since` that did not finish, by Reference,
    each with what the server recorded of it. A message another one joined
    ends as their turn does; the screen looks right either way."""
    with (STATE / "api.log").open("rb") as log:
        log.seek(since)
        lines = log.read().decode(errors="replace").splitlines()
    rows = [json.loads(line)["fields"] for line in lines if '"message event"' in line]
    events = {}
    for at, fields in enumerate(rows):
        events.setdefault(fields["ref"], []).append(
            (at, fields["session"], f"{fields['event']} {fields['code']}".strip()))
    started = {ref: seen for ref, seen in events.items() if "started" in [each[2] for each in seen]}
    if not started:
        return "no message started in the server's log"
    left = {ref: [each[2] for each in seen] for ref, seen in started.items()
            if "finished" not in [each[2] for each in seen]}
    if not stops_joined_messages():
        return left

    def joined(ref):
        """Recorded as stopped, once, just when the computer took another
        message of the conversation into its turn (MSG-30)."""
        seen = events[ref]
        if left[ref][-1] != JOINED_AS_STOPPED or left[ref].count("started") != 1:
            return False
        began = next(at for at, _, event in seen if event == "started")
        return any(session == seen[0][1] and began < at < seen[-1][0] and event == "claimed"
                   for other in started if other != ref for at, session, event in events[other])

    excused = [ref for ref in left if joined(ref)]
    print(f"MSG-30: {len(excused)} of {len(started)} messages recorded as stopped when another one joined", flush=True)
    if flow in ALWAYS_STOPS and not excused:
        return "MSG-30 did not show: this release no longer needs the exception"
    return {ref: seen for ref, seen in left.items() if ref not in excused}


def test_of(flow):
    return FLOWS[int(flow.removesuffix(DISK_SLEEP))]


def run_flow(binary, flow, env, attempts):
    name = test_of(flow)
    result, seconds, log = "failed", 0.0, None
    for attempt in range(1, attempts + 1):
        log = STATE / f"flow-{flow}-{attempt}.log"
        print(f"── Flow {flow} ({name}), attempt {attempt} of {attempts}", flush=True)
        started = time.time()
        done = threading.Event()
        keeper = threading.Thread(target=keep_runtime_logs, args=(done,), daemon=True)
        keeper.start()
        with log.open("w") as out:
            process = subprocess.Popen(
                [binary, f"shell::release_gate::{name}", "--exact", "--test-threads=1", "--nocapture"],
                cwd=UI, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT, text=True)
            for line in process.stdout:
                sys.stdout.write(line)
                out.write(line)
            process.wait()
        done.set()
        keeper.join()
        seconds = time.time() - started
        text = log.read_text()
        if PASSED in text:
            result = "passed"
        elif KNOWN in text:
            result = "known failure"
        elif SKIPPED in text:
            result = "skipped"
        elif INFRA in text:
            result = "infra"
        else:
            result = "failed"
        if result in ("passed", "skipped", "known failure"):
            break
    return result, seconds, log


def detail(result, log):
    text = log.read_text()
    if result == "skipped":
        return next((line.split(": ", 2)[-1] for line in text.splitlines() if line.startswith(SKIPPED)), "")
    if result == "known failure":
        return next(line.split(": ", 2)[-1] for line in text.splitlines() if line.startswith(KNOWN))
    if result in ("failed", "infra"):
        expected = next((line[10:] for line in text.splitlines() if line.startswith("expected: ")), "see log")
        seen = next((line[15:] for line in text.splitlines() if line.startswith("UI state seen: ")), "see log")
        return f"expected {expected}; seen: {seen}"[:400]
    return ""


def run_here(flows, args, timings):
    """The flows one after another on this process's own stack."""
    rows = []
    timings["stack start and seed"] = 0.0
    binary = None if args.seed_only else test_binary()
    for disk_sleep in (False, True):
        group = [flow for flow in flows if flow.endswith(DISK_SLEEP) == disk_sleep]
        if not group:
            continue
        mark = time.time()
        stack = start_stack(disk_sleep)
        try:
            target = write_target(disk_sleep)
            timings["stack start and seed"] += time.time() - mark
            if args.seed_only:
                print(target.read_text())
                return None
            env = gate_environment(target)
            known = swept()
            for flow in group:
                before, since = worker_runs(), server_log()
                result, seconds, log = run_flow(binary, flow, env, args.attempts)
                rows.append((flow, test_of(flow), result, seconds, detail(result, log)))
                # An Intern that does not read its thread's result asks for
                # the work again until it does; the flow alone passes then.
                if flow == "7" and result == "passed" and (runs := worker_runs() - before) != 1:
                    rows[-1] = (flow, test_of(flow), "failed", seconds,
                                f"one task ran {runs} worker threads; expected exactly 1")
                if flow in JOINS and result == "passed" and (left := unfinished(since, flow)):
                    rows[-1] = (flow, test_of(flow), "failed", seconds,
                                f"messages that started and did not finish: {left}")
                # Whatever the flow saw, some other flow's agent was stopped.
                if crossed := swept() - known:
                    known |= crossed
                    rows[-1] = (flow, test_of(flow), "failed", seconds,
                                f"a computer started here stopped the other computers' agents: {SWEPT!r} in "
                                f"runtime-logs/{sorted(crossed)[0]}.log")
                if rows[-1][2] in ("failed", "infra"):
                    try:
                        print(f"Flow {flow} is red. Its stack is kept in {evidence.keep_all(flow)}", flush=True)
                    except Exception as error:  # never hides the result it reports on
                        print(f"Flow {flow} is red. Its stack was not kept: {error}"[:300], flush=True)
        finally:
            if args.keep and group[-1] == flows[-1]:
                print(f"The stack is still running (launcher pid {stack.pid}); state in {STATE}")
            else:
                stop_stack(stack)
                # Its computers went with it. Their logs and evidence are in STATE.
                computer.remove_data(STATE / "computers")
    return rows


def share_out(flows, stacks):
    """`flows` over at most `stacks` stacks, longest first onto the least loaded."""
    shares = [[] for _ in range(min(stacks, len(flows)))]
    cost = lambda flow: SECONDS.get(flow, 20)  # noqa: E731
    for flow in sorted(flows, key=cost, reverse=True):
        min(shares, key=lambda share: sum(map(cost, share))).append(flow)
    return shares


def run_stacks(shares, attempts):
    """Each share on a stack of its own: ports, database, state folder. They
    share the Postgres server and the built binaries. Returns every row."""
    prepare_database()
    running = []
    for index, share in enumerate(shares):
        state = STATE / f"stack-{index}"
        state.mkdir(exist_ok=True)
        (state / "rows.json").unlink(missing_ok=True)
        env = {**os.environ, "ZUSE_TEAM_LIVE_STATE": str(state), "ZUSE_TEAM_LIVE_PORT": str(PORT + 100 * index),
               "ZUSE_TEAM_LIVE_DATABASE": f"zuse_team_live_stack{index}"}
        env.pop("GITHUB_STEP_SUMMARY", None)
        out = (state / "out.log").open("w")
        print(f"Stack {index}: flows {' '.join(share)} (output in {state / 'out.log'})", flush=True)
        running.append((state, share, subprocess.Popen(
            [sys.executable, str(Path(__file__).resolve()), "--no-build", "--stacks", "1",
             "--attempts", str(attempts), "--rows", str(state / "rows.json"), *share],
            cwd=ROOT, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT)))
    rows = []
    try:
        for state, share, process in running:
            process.wait()
            print(f"::group::{state.name}: flows {' '.join(share)}\n{(state / 'out.log').read_text()}\n::endgroup::",
                  flush=True)
            path = state / "rows.json"
            done = json.loads(path.read_text()) if path.exists() else []
            rows += done
            # A stack that fell over takes its remaining flows with it, visibly.
            rows += [(flow, test_of(flow), "infra", 0, f"its stack did not finish, see {state.name}/out.log")
                     for flow in share if flow not in [row[0] for row in done]]
    finally:
        for _, _, process in running:
            if process.poll() is None:
                process.send_signal(signal.SIGINT)
        for _, _, process in running:
            process.wait()
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("flows", nargs="*", metavar="FLOW", help=f"1-{len(FLOWS)}, or e.g. 15{DISK_SLEEP}")
    parser.add_argument("--no-build", action="store_true", help="the test binary is already built")
    parser.add_argument("--build-only", action="store_true", help="build the test binary and stop")
    parser.add_argument("--attempts", type=int, default=int(os.environ.get("ZUSE_GATE_ATTEMPTS", "1")))
    parser.add_argument("--keep", action="store_true", help="leave the stack running afterwards")
    parser.add_argument("--seed-only", action="store_true", help="start the stack, seed it and stop")
    parser.add_argument("--stacks", type=int, default=int(os.environ.get("ZUSE_FAST_FLOWS_STACKS", "1")),
                        help="run the flows on this many stacks side by side (default 1)")
    parser.add_argument("--part", metavar="I/N",
                        help="run only the I-th of N even shares of the flows (CI splits them over runners)")
    parser.add_argument("--rows", type=Path, help="also write each flow's result to this file, as JSON")
    args = parser.parse_args()
    flows = args.flows or list(DEFAULT)
    for flow in flows:
        if flow.removesuffix(DISK_SLEEP) not in map(str, FLOWS):
            parser.error(f"unknown flow {flow} (flows are 1-{len(FLOWS)}, or e.g. 15{DISK_SLEEP})")
    if args.part:
        part, parts = map(int, args.part.split("/"))
        if not 1 <= part <= parts:
            parser.error(f"--part {args.part}: I goes from 1 to N")
        mine = share_out(flows, parts)[part - 1:part]
        if not mine:
            print(f"Part {args.part}: fewer flows than parts, nothing to run")
            return 0
        flows = [flow for flow in flows if flow in mine[0]]
        print(f"Part {args.part}: flows {' '.join(flows)}", flush=True)
    STATE.mkdir(parents=True, exist_ok=True)
    timings = {}
    started = time.time()
    if not args.no_build:
        # Before the stack starts, and with the caller's own network settings.
        print("Building the gate's tests…", flush=True)
        subprocess.run(cargo("--no-run"), cwd=ROOT, check=True)  # shows a compile error
        timings["test build"] = time.time() - started
        print(f"Tests built in {timings['test build']:.0f}s", flush=True)
    if args.build_only:
        return 0
    for binary in ("zuse-cloud-api", "zuse-cli", "zuse-cloud-runtime"):
        if not (BIN / binary).is_file():
            raise SystemExit(f"{BIN / binary} is missing: build the stack first (scripts/fast-flows.sh does)")
    # The database server this run starts ends with it, so the next run on
    # this machine finds its port free.
    ours = not database_running()
    try:
        if args.stacks > 1 and not args.seed_only and not args.keep:
            rows = run_stacks(share_out(flows, args.stacks), args.attempts)
            rows.sort(key=lambda row: flows.index(row[0]))
        else:
            rows = run_here(flows, args, timings)
            if rows is None:
                return 0
    finally:
        if ours and not args.keep:
            stop_database()
    failed = any(row[2] in ("failed", "infra") for row in rows)
    if args.rows:
        args.rows.write_text(json.dumps(rows))
    total = time.time() - started
    lines = ["### Fast flows (local stack, scripted model: a script-level check, not verification)", "",
             "| Flow | Test | Result | Seconds |", "| --- | --- | --- | --- |"]
    for flow, name, result, seconds, why in rows:
        shown = result if result == "passed" else f"**{result}**: {why}"
        lines.append(f"| {flow} | {name} | {shown} | {seconds:.0f} |")
    lines += ["", "| Step | Seconds |", "| --- | --- |",
              *[f"| {step} | {seconds:.0f} |" for step, seconds in timings.items()],
              f"| flows, added up | {sum(row[3] for row in rows):.0f} |", f"| total | {total:.0f} |"]
    report = "\n".join(lines)
    print(report, flush=True)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as out:
            out.write(report + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    os.umask(0o077)
    if len(sys.argv) > 1 and sys.argv[1] == "token":
        token()
    elif len(sys.argv) > 1 and sys.argv[1] == "restart-api":
        restart_api()
    elif len(sys.argv) > 1 and sys.argv[1] == "chat-event":
        chat_event(*sys.argv[2:])
    elif len(sys.argv) > 1 and sys.argv[1] == "fault":
        import faults
        raise SystemExit(faults.main(sys.argv[2:]))
    else:
        raise SystemExit(main())

#!/usr/bin/env python3
"""Build and supervise the isolated team acceptance stack."""
import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import shlex
import shutil
import signal
import subprocess
import sys
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import base
from database import DATABASE, PG, ROOT, SCHEMA, database_url
from services import CHAT_APP, CLIENT, CREDIT_MODELS, PAYMENT_SECRET, PEOPLE, SOLO_WORKSPACE, WORKSPACE, b64, run

HERE = Path(__file__).resolve().parent
STATE = Path(os.environ.get("ZUSE_TEAM_LIVE_STATE", ROOT / ".context/live-test-1208")).resolve()
# CARGO_TARGET_DIR (CI, the build box) or the checkout's own target directory.
TARGET = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / ".context/native-typecheck-target").resolve()
DIST = ROOT / ".context/dist-live"
PORT = int(os.environ.get("ZUSE_TEAM_LIVE_PORT", "18540"))
API = f"http://127.0.0.1:{PORT}"
# On Linux the API listens behind link.py, which can cut a connection to it.
API_PORT = PORT + 2 if sys.platform == "linux" else PORT
DIRECTORY = f"http://127.0.0.1:{PORT + 1}"
# The API alone reads the database through a link that counts (database_link.py).
DATABASE_LINK = PORT + 3
DB = database_url(DATABASE) + f"&options=-csearch_path%3D{SCHEMA}"
# The cargo profile the stack is built with (CI builds with `ci`).
PROFILE = os.environ.get("ZUSE_TEAM_LIVE_PROFILE", "dev")
BIN = TARGET / ("debug" if PROFILE == "dev" else PROFILE)
CLI = BIN / "zuse-cli"
CLOUD = BIN / "zuse-cloud-api"
# Another runtime may act as the computers (scripts/old-runtime-flows.sh).
# Resolved, because a runtime checks the wrapper around it by its real path.
GUEST = Path(os.environ.get("ZUSE_TEAM_LIVE_GUEST") or BIN / "zuse-cloud-runtime").resolve()


def json_http(url, body=None, headers=None):
    request = Request(url, None if body is None else json.dumps(body).encode(),
                      {"Content-Type": "application/json", **(headers or {})})
    with urlopen(request, timeout=5) as response:
        return json.load(response)


def build(build_browser):
    build_env = {**os.environ, "CARGO_TARGET_DIR": str(TARGET)}
    subprocess.run(["cargo", "build", "--locked", "--profile", PROFILE, "-p", "zuse-cloud-api",
                    "-p", "zuse-cli", "-p", "zuse-cloud-guest",
                    "--features", "zuse-cloud-api/local-acceptance,zuse-cli/local-acceptance,zuse-cloud-guest/local-acceptance"],
                   env=build_env, cwd=ROOT, check=True)
    if not build_browser:
        return
    tools = ROOT / ".context/browser-tools"
    subprocess.run(["flock", str(ROOT / ".context/web-build.lock"), "env",
                    f"PATH={tools}:{os.environ['PATH']}",
                    f"CARGO_TARGET_DIR={ROOT / '.context/workspaces-browser-target'}",
                    f"TRUNK_BIN={tools / 'trunk'}", str(ROOT / "scripts/build-web.sh"),
                    "--wasm", "--dist", str(DIST)], cwd=ROOT, check=True)


def local_environment(closure_workspaces=()):
    directory_key = STATE / "directory.pem"
    if not directory_key.exists():
        subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt",
                        "rsa_keygen_bits:2048", "-out", str(directory_key)], check=True,
                       stderr=subprocess.DEVNULL)
    state_key = STATE / "stack-keys.json"
    if not state_key.exists():
        private = run("openssl", "genpkey", "-algorithm", "ED25519", "-outform", "DER")
        public = run("openssl", "pkey", "-inform", "DER", "-pubout", "-outform", "DER",
                     input=private)
        jwk = {"kty": "OKP", "crv": "Ed25519", "x": b64(public[-32:]), "d": b64(private[-32:])}
        state_key.write_text(json.dumps({"master": b64(secrets.token_bytes(32)), "jwk": jwk}))
    keys = json.loads(state_key.read_text())
    harness = STATE / "harness"
    harness.mkdir(exist_ok=True)
    claude = harness / "claude"
    if not claude.is_symlink():
        claude.symlink_to(HERE / "model-cli.py")
    repository = STATE / "repo.git"
    if not repository.exists():
        checkout = STATE / "fixture-repo"
        # A run that stopped between the commit and the clone left this
        # behind; a second commit in it has nothing to add and fails.
        shutil.rmtree(checkout, ignore_errors=True)
        checkout.mkdir()
        subprocess.run(["git", "init", "-b", "main", str(checkout)], check=True, stdout=subprocess.DEVNULL)
        (checkout / "README.md").write_text("# Team Live test repository\n")
        run("git", "-C", str(checkout), "add", "README.md")
        run("git", "-C", str(checkout), "-c", "user.name=Team Live", "-c", "user.email=team@example.test",
            "commit", "-m", "Add fixture")
        run("git", "clone", "--bare", str(checkout), str(repository), stderr=subprocess.DEVNULL)
        run("git", "--git-dir", str(repository), "update-server-info")
        (STATE / "repo-head").write_bytes(run("git", "--git-dir", str(repository), "rev-parse", "HEAD"))
    git = harness / "git"
    if not git.is_symlink():
        git.symlink_to(HERE / "git-fixture.sh")
    device_key = STATE / "device.jwk"
    device_key.write_text(json.dumps(keys["jwk"]))
    session_home = STATE / "home"
    session_home.mkdir(exist_ok=True)
    session_user = pwd.getpwuid(os.getuid()).pw_name
    embedded_accounts = [f"organization:{org}" for org in (SOLO_WORKSPACE, *closure_workspaces)]
    billing_writers = dict.fromkeys([f"organization:{WORKSPACE}", "user_alice", "user_bruno",
                                    *embedded_accounts])
    return {
        "PATH": f"{harness}:{os.environ['PATH']}", "HOME": str(session_home),
        "USER": session_user, "LOGNAME": session_user,
        "NO_PROXY": "127.0.0.1", "HTTPS_PROXY": "http://127.0.0.1:1", "HTTP_PROXY": "http://127.0.0.1:1", "RUST_LOG": "info", "RUST_MIN_STACK": "16777216",
        "DO_NOT_TRACK": "1", "ZUSE_DEPLOYMENT_ENVIRONMENT": "local",
        "ZUSE_LOCAL_DIRECTORY_ORIGIN": DIRECTORY,
        "ZUSE_LOCAL_COMPUTERS": str(STATE / "computers"),
        "ZUSE_LOCAL_HARNESS_PATH": str(harness),
        "ZUSE_LOCAL_GH_ROOT": str(STATE / "managed-cli"),
        "ZUSE_LOCAL_GUEST_BINARY": str(GUEST),
        "ZUSE_LOCAL_BASE_REPORT": str(STATE / "local-base-certification.json"),
        "ZUSE_LOCAL_BASE_PUBLIC_KEY": str(STATE / "local-base-signing.pub"),
        "ZUSE_LOCAL_BASE_SIGNATURE": str(STATE / "local-base-certification.sig"),
        "ZUSE_CLOUD_TEST_GUEST_BIN": str(guest_wrapper()),
        "WORKOS_CLIENT_ID": CLIENT, "ZUSE_WORKOS_CLIENT_ID": CLIENT,
        "WORKOS_ISSUER": DIRECTORY, "WORKOS_JWKS_URL": f"{DIRECTORY}/sso/jwks/{CLIENT}",
        "WORKOS_API_KEY": "sk_team_live_directory",
        "ZUSE_WORKOS_API_BASE": DIRECTORY, "ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP": "1",
        "API_ISSUER": API, "ZUSE_API_URL": API, "ZUSE_CLOUD_API_URL": API,
        "CLOUD_PUBLIC_API_URL": API, "ZUSE_CLOUD_PUBLIC_ORIGIN": API,
        "ZUSE_CLOUD_DATABASE_URL": DB, "ZUSE_CLOUD_LISTEN": f"127.0.0.1:{API_PORT}",
        "ZUSE_CLOUD_RELEASE_DATABASE_URL": DB,
        "ZUSE_CLOUD_ACCESS_POLICY": "entitled", "ZUSE_CLOUD_RUNTIME_WRITES": "true",
        "ZUSE_CLOUD_ACCOUNT_EVENTS": "true",
        "ORGANIZATION_WORKSPACES_ENABLED": "true",
        "ZUSE_BROKEBOY_ACCOUNTS": ",".join(embedded_accounts), "BROKEBOY_ENVIRONMENT": "test",
        "ZUSE_CLOUD_BILLING_WRITE_ACCOUNTS": ",".join(billing_writers),
        "ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS": f"organization:{WORKSPACE},user_alice,user_bruno",
        "ZUSE_CLOUD_AUTH_WRITE_ACCOUNTS": f"organization:{WORKSPACE},user_alice,user_bruno,user_dana",
        "ZUSE_CLOUD_PROJECT_WRITE_ACCOUNTS": f"organization:{WORKSPACE},user_alice,user_bruno",
        "CLOUD_DATA_ENCRYPTION_KEY": keys["master"],
        "RELAY_MINT_PRIVATE_JWK": json.dumps(keys["jwk"]),
        "ZUSE_CLOUD_AUTH_DRIVER": str(HERE / "auth-driver.py"),
        **{f"ZUSE_AUTH_{agent}_BINARY": str(claude) for agent in ("CLAUDE", "CODEX", "GROK")},
        "CLOUD_TRANSCRIPT_R2_ENDPOINT": DIRECTORY, "CLOUD_TRANSCRIPT_R2_BUCKET": "team-live-objects",
        "CLOUD_TRANSCRIPT_R2_ACCESS_KEY_ID": "teamlive", "CLOUD_TRANSCRIPT_R2_SECRET_ACCESS_KEY": "local-only",
        "ZUSE_CLOUD_PLUGIN_ENCRYPTION_KEY": keys["master"],
        "ZUSE_CLOUD_PLUGIN_APP_ORIGIN": DIRECTORY,
        "ZUSE_CLOUD_GITHUB_ORIGIN": DIRECTORY, "GITHUB_APP_ID": "817",
        "GITHUB_APP_PRIVATE_KEY_FILE": str(directory_key), "GITHUB_APP_SLUG": "team-live",
        "GITHUB_APP_CLIENT_ID": "team-live", "GITHUB_APP_CLIENT_SECRET": "local-only",
        "GITHUB_WEBHOOK_SECRET": "team-live-github",
        "STRIPE_SECRET_KEY": "sk_test_team_live", "STRIPE_ENVIRONMENT": "sandbox",
        "STRIPE_WEBHOOK_SECRET": PAYMENT_SECRET, "STRIPE_PRICE_CLOUD_STARTER_V1": "price_team_live",
        "STRIPE_CLOUD_BILLING_MODE": "subscription-only",
        "STRIPE_PRICE_CLOUD_TRIAL_FEE_V1": "price_team_live_trial",
        "STRIPE_PREPAID_CREDIT_PRICE_ID": "price_team_live_minutes",
        "MACHINE_LIVE_CHECKOUT_ENABLED": "true",
        "BOUNDLESS_INFERENCE_KEY": "team-live-models",
        "BOUNDLESS_INFERENCE_URL": DIRECTORY + "/fixture-models/v1/responses",
        "ZUSE_INFERENCE_MODELS": json.dumps(CREDIT_MODELS),
        "ZUSE_SLACK_ENABLED": "true", "SLACK_SIGNING_SECRET": CHAT_APP["signing_secret"],
        "SLACK_CLIENT_ID": "team-live-chat-app", "SLACK_CLIENT_SECRET": "local-only",
        # The connect flow insists on HTTPS; flows.py drives it over loopback.
        "ZUSE_SLACK_REDIRECT_URI": API.replace("http:", "https:") + "/slack/oauth/callback",
        # Real computers have a resident supervisor; it needs Linux's /proc.
        **({"ZUSE_LOCAL_COMPUTER": str(HERE / "computer.py")} if sys.platform == "linux" else {}),
        "ZUSE_AUTOMATIONS_ENABLED": "true", "ZUSE_WORKSPACE_AUTOMATIONS": "1",
        "ZUSE_CLOUD_DEVICE_SIGNING_KEY_FILE": str(device_key),
        "ZUSE_CLOUD_DEVICE_ISSUER": API, "ZUSE_CLOUD_DEVICE_DATABASE_URL": DB,
    }


def guest_wrapper():
    """The provider starts the guest with a cleared environment, so the
    wrapper carries the paths of this checkout and this build."""
    wrapper = STATE / "guest.sh"
    wrapper.write_text(f"""#!/usr/bin/env bash
# Written by launch.py. The provider captures guest diagnostics on stderr.
set -euo pipefail
export CLAUDE_CODE_EXECUTABLE={shlex.quote(str(HERE / "model-cli.py"))}
export ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP=1
# A model that sends nothing is given up on after seconds, not minutes.
export ZUSE_LOCAL_MODEL_WAIT_DIVISOR=${{ZUSE_LOCAL_MODEL_WAIT_DIVISOR:-20}}
export TEAM_LIVE_MODEL_LOG={shlex.quote(str(STATE / "model-wire.log"))}
guest_args=("$@")
while [ "$#" -gt 0 ]; do
    case "$1" in
        --api-url)
            export ZUSE_API_URL="$2" ZUSE_CLOUD_API_URL="$2"
            ;;
        --workspace-root)
            cd -- "$2"
            ;;
    esac
    shift
done
exec {shlex.quote(str(GUEST))} "${{guest_args[@]}}" >&2
""")
    wrapper.chmod(0o700)
    return wrapper


def database_cluster():
    return Path(os.environ.get("ZUSE_TEAM_LIVE_POSTGRES") or ROOT / ".context/workspaces-postgres")


def database_running():
    status = subprocess.run(["pg_ctl", "-D", str(database_cluster() / "data"), "status"], capture_output=True)
    return status.returncode == 0


def stop_database():
    subprocess.run(["pg_ctl", "-D", str(database_cluster() / "data"), "stop", "-m", "fast"], capture_output=True)


def stop_other_database():
    """A server an earlier run left on this port, over a data folder that is
    not this run's (or is gone), holds the port and socket: stop it."""
    lock = Path("/tmp/.s.PGSQL.55439.lock")
    try:
        other = Path(lock.read_text().splitlines()[1].strip())
    except (OSError, IndexError):
        return
    if other.resolve() != (database_cluster() / "data").resolve():
        subprocess.run(["pg_ctl", "-D", str(other), "stop", "-m", "fast"], capture_output=True)


def prepare_database():
    cluster = database_cluster()
    if not (cluster / "data/PG_VERSION").exists():
        cluster.mkdir(parents=True, exist_ok=True)
        subprocess.run(["initdb", "-D", str(cluster / "data"), "--auth=trust", "--username=zuse_test"],
                       check=True)
    if not database_running():
        stop_other_database()
        subprocess.run(["pg_ctl", "-D", str(cluster / "data"), "-o", "-p 55439 -h 127.0.0.1 -k /tmp",
                        "-l", str(cluster / "server.log"), "start"], check=True)
    addresses = run("psql", *PG, "-XAt", "-d", "postgres", "-c", "SHOW listen_addresses").decode().strip()
    if addresses != "127.0.0.1":
        raise RuntimeError(f"Expected a loopback-only Postgres cluster, found {addresses!r}")
    subprocess.run([sys.executable, str(HERE / "database.py")], check=True)


def wait_http(url):
    for _ in range(100):
        try:
            return urlopen(url, timeout=1).close()
        except OSError:
            time.sleep(0.1)
    raise RuntimeError(f"Service did not become ready at {url}")


def settle():
    snapshot = json_http(f"{DIRECTORY}/fixture/freeze-usage", {})
    sampled_at = datetime.fromtimestamp(snapshot["timestampMs"] / 1000, timezone.utc)
    start = sampled_at.replace(hour=0, minute=0, second=0, microsecond=0)
    after_close = start + timedelta(days=1, hours=2)
    env = {
        **local_environment(),
        "BOXD_BILLING_ENABLED": "true", "BOXD_ADAPTER_ENABLED": "true",
        "BOXD_BILLING_CUTOVER_AT": start.isoformat(),
        "BOXD_API_KEY": "team-live-provider", "BOXD_ORG": "team-live",
        "ZUSE_LOCAL_SETTLE_AT_MS": str(int(after_close.timestamp() * 1000)),
    }
    subprocess.run([str(CLOUD), "billing-worker", "--once"], env=env, check=True)


def stack(run_clients, closure_workspaces=()):
    env = local_environment(closure_workspaces)
    counted = {name: value.replace(":55439/", f":{DATABASE_LINK}/") if value == DB else value
               for name, value in env.items()}
    prepare_database()
    processes = {}

    def start(label, *argv, child_env=env):
        with (STATE / f"{label}.log").open("w") as log:
            processes[label] = subprocess.Popen(argv, cwd=ROOT, env=child_env,
                                                stdin=subprocess.DEVNULL, stdout=log,
                                                stderr=subprocess.STDOUT, start_new_session=True)

    def stop(*_):
        raise KeyboardInterrupt

    restarts = []

    def restart_api():
        """SIGUSR1 (flows.py restart-api): the API goes down and comes back,
        as it does in a deploy, under whatever is connected to it."""
        api = processes["api"]
        os.killpg(api.pid, signal.SIGTERM)
        try:
            api.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(api.pid, signal.SIGKILL)
            api.wait()
        with (STATE / "api.log").open("a") as log:
            processes["api"] = subprocess.Popen([CLOUD, "serve"], cwd=ROOT, env=counted,
                                                stdin=subprocess.DEVNULL, stdout=log,
                                                stderr=subprocess.STDOUT, start_new_session=True)
        wait_http(f"{API}/readyz")
        count = int((STATE / "api.restarts").read_text()) + 1 if (STATE / "api.restarts").exists() else 1
        (STATE / "api.restarts").write_text(str(count))

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGUSR1, lambda *_: restarts.append(1))
    (STATE / "api.restarts").unlink(missing_ok=True)
    try:
        start("services", sys.executable, HERE / "services.py", str(PORT + 1), STATE)
        wait_http(f"{DIRECTORY}/health")
        subprocess.run([str(CLOUD), "plugin-migrate"], env=env, check=True)
        base.register(env, CLOUD)
        for organization in (SOLO_WORKSPACE, *closure_workspaces):
            subprocess.run([str(CLOUD), "billing-enroll", "--owner", f"organization:{organization}"],
                           env=env, check=True)
        if API_PORT != PORT:
            start("link", sys.executable, HERE / "link.py", str(PORT), str(API_PORT), STATE)
        start("database-link", sys.executable, HERE / "database_link.py", str(DATABASE_LINK), "55439", STATE)
        start("api", CLOUD, "serve", child_env=counted)
        wait_http(f"{API}/readyz")
        start("worker", CLOUD, "worker", "--poll-interval-ms", "250")
        start("authority", CLOUD, "auth-worker")
        start("automations", CLOUD, "automation-worker")
        clients = {}
        if run_clients:
            for index, person in enumerate(PEOPLE):
                try:
                    signed_in = json_http(f"{DIRECTORY}/fixture/sign-in/{person}")
                except HTTPError as error:
                    if error.code != 404:
                        raise
                    print(f"Skipping deleted fixture account {person}", flush=True)
                    continue
                profile = STATE / "profiles" / person
                account = profile / "account"
                account.mkdir(parents=True, exist_ok=True)
                (account / "session.json").write_text(json.dumps({
                    "refreshToken": signed_in["refresh_token"], "user": {
                        "id": signed_in["user"]["id"], "email": signed_in["user"]["email"],
                        "name": person.title()}}))
                client_env = {**env, "ZUSE_DATA_DIR": str(profile)}
                port = PORT + 10 + index
                token = secrets.token_urlsafe(32)
                if person in ("alice", "bruno"):
                    # Bridge enrollment is separate from the engine profile lock.
                    bridge = STATE / "bridge" / person
                    bridge_account = bridge / "account"
                    bridge_account.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(account / "session.json", bridge_account / "session.json")
                    bridge_env = {**env, "ZUSE_DATA_DIR": str(bridge)}
                    enrolled = subprocess.run([str(CLI), "bridge-enroll", "--name", "Linux"],
                                              env=bridge_env, capture_output=True, text=True, timeout=15)
                    (STATE / f"{person}-enrollment.log").write_text(enrolled.stdout + enrolled.stderr)
                    if enrolled.returncode == 0:
                        start(f"{person}-bridge", CLI, "bridge", child_env=bridge_env)
                start(f"{person}-client", CLI, "--ipc-port", str(PORT + 20 + index),
                      "serve", "--listen", f"127.0.0.1:{port}", "--assets", DIST,
                      f"--token={token}", child_env=client_env)
                clients[person] = {"origin": f"http://127.0.0.1:{port}", "browserToken": token}
        (STATE / "clients.json").write_text(json.dumps(clients))
        print(f"Loopback API ready at {API}. Logs and browser profiles are in {STATE}.", flush=True)
        while True:
            if restarts:
                restarts.clear()
                restart_api()
            for label, process in processes.items():
                if process.poll() is not None:
                    raise RuntimeError(f"{label} exited with status {process.returncode}, see {STATE / (label + '.log')}")
            time.sleep(0.2)
    except KeyboardInterrupt:
        pass
    finally:
        for process in processes.values():
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
        for process in processes.values():
            try:
                process.wait(timeout=6)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()


if __name__ == "__main__":
    os.umask(0o077)
    STATE.mkdir(parents=True, exist_ok=True)
    parser = argparse.ArgumentParser()
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--api-only", action="store_true")
    parser.add_argument("--settle", action="store_true", help="Settle measured fixture time as a closed UTC day")
    parser.add_argument("--closure-workspace", action="append", default=[], metavar="ORG_ID",
                        help="Enroll an additional disposable loopback workspace in embedded billing")
    args = parser.parse_args()
    if any(not re.fullmatch(r"org_[A-Za-z0-9_]+", org) or org == WORKSPACE
           for org in args.closure_workspace):
        parser.error("--closure-workspace must name a disposable organization")
    if args.settle:
        settle()
        sys.exit(0)
    if not args.no_build:
        build(not args.api_only)
    stack(not args.api_only, tuple(dict.fromkeys(args.closure_workspace)))

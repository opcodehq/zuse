#!/usr/bin/env python3
"""Build and supervise the isolated team acceptance stack."""
import argparse
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import sys
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from database import PG, ROOT, SCHEMA, database_url
from services import CLIENT, PAYMENT_SECRET, PEOPLE, WORKSPACE, b64, run

HERE = Path(__file__).resolve().parent
STATE = ROOT / ".context/live-test-1208"
TARGET = ROOT / ".context/native-typecheck-target"
DIST = ROOT / ".context/dist-live"
API = "http://127.0.0.1:18540"
DIRECTORY = "http://127.0.0.1:18541"
DB = database_url("zuse_team_live") + f"&options=-csearch_path%3D{SCHEMA}"
CLI = TARGET / "debug/zuse-cli"
CLOUD = TARGET / "debug/zuse-cloud-api"


def json_http(url, body=None, headers=None):
    request = Request(url, None if body is None else json.dumps(body).encode(),
                      {"Content-Type": "application/json", **(headers or {})})
    with urlopen(request, timeout=5) as response:
        return json.load(response)


def build():
    build_env = {**os.environ, "CARGO_TARGET_DIR": str(TARGET)}
    subprocess.run(["cargo", "build", "--locked", "-p", "zuse-cloud-api",
                    "-p", "zuse-cli", "-p", "zuse-cloud-guest",
                    "--features", "zuse-cloud-api/local-acceptance,zuse-cli/local-acceptance"],
                   env=build_env, cwd=ROOT, check=True)
    tools = ROOT / ".context/browser-tools"
    subprocess.run(["flock", str(ROOT / ".context/web-build.lock"), "env",
                    f"PATH={tools}:{os.environ['PATH']}",
                    f"CARGO_TARGET_DIR={ROOT / '.context/workspaces-browser-target'}",
                    f"TRUNK_BIN={tools / 'trunk'}", str(ROOT / "scripts/build-web.sh"),
                    "--dist", str(DIST)], cwd=ROOT, check=True)


def local_environment():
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
        checkout.mkdir(exist_ok=True)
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
    return {
        "PATH": f"{harness}:{os.environ['PATH']}", "HOME": str(session_home),
        "NO_PROXY": "127.0.0.1", "HTTPS_PROXY": "http://127.0.0.1:1", "HTTP_PROXY": "http://127.0.0.1:1", "RUST_LOG": "info", "RUST_MIN_STACK": "16777216",
        "DO_NOT_TRACK": "1", "ZUSE_DEPLOYMENT_ENVIRONMENT": "local",
        "ZUSE_LOCAL_DIRECTORY_ORIGIN": DIRECTORY,
        "ZUSE_LOCAL_COMPUTERS": str(STATE / "computers"),
        "ZUSE_LOCAL_HARNESS_PATH": str(harness),
        "ZUSE_CLOUD_TEST_GUEST_BIN": str(HERE / "guest.sh"),
        "WORKOS_CLIENT_ID": CLIENT, "ZUSE_WORKOS_CLIENT_ID": CLIENT,
        "WORKOS_ISSUER": DIRECTORY, "WORKOS_JWKS_URL": f"{DIRECTORY}/sso/jwks/{CLIENT}",
        "WORKOS_API_KEY": "sk_team_live_directory",
        "ZUSE_WORKOS_API_BASE": DIRECTORY, "ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP": "1",
        "API_ISSUER": API, "ZUSE_API_URL": API, "ZUSE_CLOUD_API_URL": API,
        "CLOUD_PUBLIC_API_URL": API, "ZUSE_CLOUD_PUBLIC_ORIGIN": API,
        "ZUSE_CLOUD_DATABASE_URL": DB, "ZUSE_CLOUD_LISTEN": "127.0.0.1:18540",
        "ZUSE_CLOUD_RELEASE_DATABASE_URL": DB,
        "ZUSE_CLOUD_ACCESS_POLICY": "entitled", "ZUSE_CLOUD_RUNTIME_WRITES": "true",
        "ZUSE_CLOUD_ACCOUNT_EVENTS": "true",
        "ORGANIZATION_WORKSPACES_ENABLED": "true", "ZUSE_CLOUD_ORGANIZATION_IDS": WORKSPACE,
        "ZUSE_CLOUD_BILLING_WRITE_ACCOUNTS": f"organization:{WORKSPACE},user_alice,user_bruno",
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
        "ZUSE_AUTOMATIONS_ENABLED": "true", "ZUSE_WORKSPACE_AUTOMATIONS": "1",
        "ZUSE_CLOUD_DEVICE_SIGNING_KEY_FILE": str(device_key),
        "ZUSE_CLOUD_DEVICE_ISSUER": API, "ZUSE_CLOUD_DEVICE_DATABASE_URL": DB,
    }


def prepare_database():
    cluster = ROOT / ".context/workspaces-postgres"
    if not (cluster / "data/PG_VERSION").exists():
        cluster.mkdir(exist_ok=True)
        subprocess.run(["initdb", "-D", str(cluster / "data"), "--auth=trust", "--username=zuse_test"],
                       check=True)
    status = subprocess.run(["pg_ctl", "-D", str(cluster / "data"), "status"], capture_output=True)
    if status.returncode:
        subprocess.run(["pg_ctl", "-D", str(cluster / "data"), "-o", "-p 55439 -h 127.0.0.1 -k /tmp",
                        "-l", str(cluster / "server.log"), "start"], check=True)
    addresses = run("psql", *PG, "-XAt", "-d", "postgres", "-c", "SHOW listen_addresses").decode().strip()
    if addresses != "127.0.0.1":
        raise RuntimeError(f"Expected a loopback-only Postgres cluster, found {addresses!r}")
    subprocess.run([sys.executable, str(HERE / "database.py")], check=True)


def managed_base(env):
    digest = run("sha256sum", str(env["ZUSE_AUTH_CLAUDE_BINARY"])).decode().split()[0]
    catalog = json.loads(run(str(CLOUD), "print-claude-base-catalog", env=env))
    release_id = "team-live-" + digest[:12]
    release = {
        "provider": "boxd", "releaseId": release_id, "artifactId": "team-live",
        "architecture": "x86_64", "certificationReportSha256": digest,
        "capabilities": {"id": "boxd", "configured": True, "managedBaseReady": True,
                         "preservesDisk": True, "preservesMemory": False, "supportsSnapshots": False,
                         "supportsDocker": False, "sizes": [{"id": "default", "label": "Standard",
                            "vcpus": 2, "memoryMib": 2048, "diskGib": 20}]},
        "harnesses": [{"agent": "claude", "version": "2.1.228", "sha256": digest,
                       "catalog": catalog}],
        "manifest": {"managedBase": True, "version": 1, "buildId": release_id,
                     "templateVersion": "fixture", "configurationDigest": "team-live", "planDigest": digest,
                     "runtimeRpcProtocol": "zuse-rpc-v1", "rustRuntimeStorageFormat": "zuse-rust-engine-v1",
                     "rustRuntimeSupervisorVersion": 1, "rustSessionCommandVersion": 1,
                     "rustRepositoryFetchVersion": 1, "rustEnvironmentRecipeVersion": 1,
                     "rustLaunchModelConfigVersion": 1, "rustLaunchAssetsVersion": 1,
                     "rustGithubCredentialsVersion": 1, "rustOrganizationExecutionVersion": 1,
                     "rustWorkloadSecretsVersion": 1, "credentialsRemoved": True, "repositories": []},
    }
    manifest = STATE / "local-base.json"
    manifest.write_text(json.dumps(release))
    subprocess.run([str(CLOUD), "register-managed-base", "--release", str(manifest)], env=env, check=True)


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


def stack(run_clients):
    env = local_environment()
    prepare_database()
    processes = {}

    def start(label, *argv, child_env=env):
        with (STATE / f"{label}.log").open("w") as log:
            processes[label] = subprocess.Popen(argv, cwd=ROOT, env=child_env,
                                                stdin=subprocess.DEVNULL, stdout=log,
                                                stderr=subprocess.STDOUT, start_new_session=True)

    def stop(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, stop)
    try:
        start("services", sys.executable, HERE / "services.py", "18541", STATE)
        wait_http(f"{DIRECTORY}/health")
        subprocess.run([str(CLOUD), "plugin-migrate"], env=env, check=True)
        managed_base(env)
        start("api", CLOUD, "serve")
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
                port = 18550 + index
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
                start(f"{person}-client", CLI, "--ipc-port", str(18560 + index),
                      "serve", "--listen", f"127.0.0.1:{port}", "--assets", DIST,
                      f"--token={token}", child_env=client_env)
                clients[person] = {"origin": f"http://127.0.0.1:{port}", "browserToken": token}
        (STATE / "clients.json").write_text(json.dumps(clients))
        print(f"Loopback API ready at {API}. Logs and browser profiles are in {STATE}.", flush=True)
        while True:
            for label, process in processes.items():
                if process.poll() is not None:
                    raise RuntimeError(f"{label} exited with status {process.returncode}, see {STATE / (label + '.log')}")
            time.sleep(0.5)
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
    args = parser.parse_args()
    if args.settle:
        settle()
        sys.exit(0)
    if not args.no_build:
        build()
    stack(not args.api_only)

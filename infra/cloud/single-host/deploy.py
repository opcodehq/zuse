#!/usr/bin/env python3
"""Operate isolated staging/production projects on one Docker host; never source env files."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import urlsplit, unquote, parse_qs

HERE = Path(__file__).resolve().parent
ENVIRONMENTS = ("staging", "production")
# Zuse Relay runs beside each environment and is deployed on its own.
RELAYS = tuple(f"relay-{name}" for name in ENVIRONMENTS)
# Worker-only cloud-computer provider keys; mirrors ProviderId::api_key_env.
PROVIDER_KEYS = ("BOXD_API_KEY", "BOAT_API_KEY", "E2B_API_KEY", "DAYTONA_API_KEY", "PRIZED_API_KEY")
# What decides whether a message on one of the service's own models may run.
# Any process may be the one that takes a message, so these stand in
# runtime.env, the one file every process reads, and nowhere else.
MODEL_SETTINGS = (
    "ZUSE_INFERENCE_MODELS", "ZUSE_INFERENCE_ACCOUNTS",
    "BOUNDLESS_PROVISIONING_KEY", "BOUNDLESS_INFERENCE_KEY", "BOUNDLESS_API_URL",
    "BOUNDLESS_INFERENCE_URL", "BOUNDLESS_UNLIMITED_MODELS", "ZUSE_BOUNDLESS_PLAN_MAP",
)


def domain(value):
    if len(value) > 253 or not re.fullmatch(
        r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}", value
    ):
        raise ValueError("Use a lowercase DNS hostname, without scheme, port or path")
    return value


def read_env(path):
    result = {}
    for line in path.read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        key, separator, value = line.partition("=")
        if not separator or not re.fullmatch(r"[A-Z][A-Z0-9_]*", key) or key in result:
            raise ValueError(f"Invalid or duplicate setting in {path.name}")
        result[key] = value
    return result


def private_write(path, content):
    with open(path, "x", opener=lambda p, f: os.open(p, f, 0o600)) as target:
        target.write(content)


def initialize(root, production, staging, image):
    domain(production)
    domain(staging)
    if production == staging:
        raise ValueError("Production and staging require different domains")
    if not image or any(c.isspace() for c in image) or any(c in image for c in "'$\"#\\"):
        raise ValueError("Use an immutable image tag or digest without env-file syntax")
    paths = [root / "edge.env"] + [root / e / f for e in ENVIRONMENTS
                                      for f in ("deploy.env", "runtime.env", "worker.env")]
    if any(p.exists() for p in paths):
        raise ValueError("Configuration already exists; edit it explicitly instead of overwriting secrets")
    root.mkdir(parents=True, exist_ok=True, mode=0o700)
    root.chmod(0o700)
    private_write(root / "edge.env", f"PRODUCTION_DOMAIN={production}\nSTAGING_DOMAIN={staging}\n")
    for name, hostname in (("production", production), ("staging", staging)):
        directory = root / name
        directory.mkdir(mode=0o700)
        memory = "384m" if name == "production" else "256m"
        worker_memory = "192m" if name == "production" else "128m"
        port = 18080 if name == "production" else 18081
        private_write(directory / "deploy.env", (
            f"ZUSE_ENV={name}\nZUSE_CLOUD_IMAGE={image}\n"
            f"APP_CPUS=1\nAPP_MEMORY={memory}\nAPP_HOST_PORT={port}\n"
            f"WORKER_CPUS=0.5\nWORKER_MEMORY={worker_memory}\n"
            "AUTH_WORKER_CPUS=0.25\nAUTH_WORKER_MEMORY=256m\n"
            "ZUSE_DATABASE_CA_FILE=/etc/ssl/certs/ca-certificates.crt\n"
        ))
        private_write(directory / "runtime.env", (
            "# Raw Docker env file: literal values, no shell or Compose expansion.\n"
            "# Provide this environment's external Postgres connection URL.\n"
            "ZUSE_CLOUD_DATABASE_URL=\n"
            "# Public HTTPS API origin; API and gateway share this issuer.\n"
            "API_ISSUER=REPLACE_WITH_CONTROL_PLANE_ISSUER\n"
            "WORKOS_CLIENT_ID=REPLACE_WITH_ENVIRONMENT_CLIENT_ID\n"
            "# Set the browser application's exact HTTPS origin(s), comma separated.\n"
            "ZUSE_CLOUD_ALLOWED_ORIGINS=\n"
            "RUST_LOG=info\n"
            "# Runtime enrollment and gateway leases share this environment database.\n"
            "ZUSE_CLOUD_RUNTIME_WRITES=true\n"
            "ZUSE_CLOUD_GATEWAY_MAX_SOCKETS=256\n"
            "ZUSE_CLOUD_GATEWAY_QUEUED_BYTES=33554432\n"
            "# Configure keys only after schema and runtime/API protocol compatibility.\n"
            "# CLOUD_DATA_ENCRYPTION_KEY=\n# RELAY_MINT_PRIVATE_JWK=\n"
            "# allowlist: each *_ACCOUNTS list below gates its feature (empty = off).\n"
            "# entitled: every signed-in account with a paid cloud entitlement and billing\n"
            "# capacity; requires the GitHub App, credential authority and billing settings.\n"
            "ZUSE_CLOUD_ACCESS_POLICY=allowlist\n"
            "# Creation is disabled until an explicit test-account allowlist is configured.\n"
            "ZUSE_CLOUD_CREATE_ACCOUNTS=\n"
            "# Enable only with the computers migration and certified authority image.\n"
            "ZUSE_CLOUD_AUTH_WRITE_ACCOUNTS=\n"
            "# true runs scheduled/event automations: API routes + automation-worker.\n"
            "# Needs migration 0062_automations.sql and an HTTPS API_ISSUER.\n"
            "ZUSE_AUTOMATIONS_ENABLED=false\n"
            "# The service's own models (internal-docs/managed-inference.md). Only here,\n"
            "# never in api.env or worker.env. An empty value is not the same as none.\n"
            + "".join(f"# {key}=\n" for key in MODEL_SETTINGS)
        ))
        private_write(directory / "worker.env", "# Provider keys are never supplied to API/auth containers.\n"
                      + "".join(f"{key}=\n" for key in PROVIDER_KEYS) + "ZUSE_CLOUD_WORKER_POLL_MS=1000\n")


def database_identity(raw):
    url = urlsplit(raw)
    if url.scheme not in ("postgres", "postgresql") or not url.hostname or not url.path.strip("/"):
        raise ValueError("Configure a valid external Postgres URL")
    return (url.hostname.lower(), url.port or 5432, unquote(url.path))


def isolated_schema_url(raw, environment):
    url = urlsplit(raw)
    values = parse_qs(url.query)
    return (unquote(url.username or "") == f"zuse_cloud_{environment}"
            and values.get("options") == [f"-csearch_path=zuse_{environment},pg_catalog"]
            and values.get("sslmode") == ["verify-full"])



def api_secret_is_readable(metadata):
    mode = metadata.st_mode & 0o777
    return ((metadata.st_uid == 10001 and mode == 0o400)
            or (metadata.st_uid == 0 and metadata.st_gid == 10001 and mode == 0o440))


def entitled(runtime):
    """ZUSE_CLOUD_ACCESS_POLICY: allowlist (default) or entitled; see crates/cloud/src/access_policy.rs."""
    policy = runtime.get("ZUSE_CLOUD_ACCESS_POLICY", "").strip()
    if policy not in ("", "allowlist", "entitled"):
        raise ValueError("ZUSE_CLOUD_ACCESS_POLICY must be allowlist or entitled")
    if policy == "entitled" and runtime.get("ZUSE_CLOUD_STAGING_BASE_PIN", "").strip():
        raise ValueError("A staging base pin cannot run under the entitled access policy")
    return policy == "entitled"


def authority_enabled(runtime):
    return entitled(runtime) or bool(runtime.get("ZUSE_CLOUD_AUTH_WRITE_ACCOUNTS", "").strip())


def automations_enabled(runtime):
    """ZUSE_AUTOMATIONS_ENABLED in runtime.env turns on the API's automation routes and the worker."""
    value = runtime.get("ZUSE_AUTOMATIONS_ENABLED", "").strip()
    if value not in ("", "true", "false"):
        # The binaries accept only the exact string "true"; "1" would silently stay off.
        raise ValueError("ZUSE_AUTOMATIONS_ENABLED must be true or false")
    return value == "true"


def require_shared_model_settings(root, name):
    """Refuse model settings only some processes would get: the others then
    refuse every message on those models that they are the first to take."""
    for filename in ("api.env", "worker.env", "storage.env"):
        path = root / name / filename
        settings = read_env(path) if path.exists() else {}
        misplaced = [key for key in MODEL_SETTINGS if key in settings]
        if misplaced:
            raise ValueError(f"Move {', '.join(misplaced)} from {filename} to runtime.env: "
                             "every process that takes messages needs the same model settings")


def github_api(root, name, runtime):
    if runtime.get("ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS", "").strip():
        raise ValueError("Native GitHub rollout belongs in API-only api.env, not shared runtime.env")
    path = root / name / "api.env"
    settings = read_env(path) if path.exists() else {}
    if not entitled(runtime) and not settings.get("ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS", "").strip():
        return False
    required = ("GITHUB_APP_ID", "GITHUB_APP_SLUG", "GITHUB_APP_CLIENT_ID", "ZUSE_CLOUD_GITHUB_ORIGIN")
    if any(not settings.get(key, "").strip() for key in required):
        raise ValueError("Native GitHub API configuration is incomplete")
    origin = urlsplit(settings["ZUSE_CLOUD_GITHUB_ORIGIN"])
    if origin.scheme != "https" or not origin.hostname or origin.username or origin.password or origin.path not in ("", "/") or origin.query or origin.fragment:
        raise ValueError("Native GitHub API origin must be an HTTPS origin")
    files = {"GITHUB_APP_PRIVATE_KEY_FILE": "app.pem", "GITHUB_APP_CLIENT_SECRET_FILE": "oauth-client-secret", "GITHUB_WEBHOOK_SECRET_FILE": "webhook-secret"}
    for key, filename in files.items():
        if settings.get(key) != f"/run/zuse/github/{filename}":
            raise ValueError("Use the API-only GitHub secret mount paths")
        secret = root / name / "github-api" / filename
        if not secret.is_file() or secret.is_symlink() or not api_secret_is_readable(secret.stat()):
            raise ValueError("GitHub API secret copies must be UID10001 mode0400 or root:GID10001 mode0440 regular files")
    if any(key in settings for key in ("GITHUB_APP_PRIVATE_KEY", "GITHUB_APP_CLIENT_SECRET", "GITHUB_WEBHOOK_SECRET")):
        raise ValueError("Native GitHub secrets must use API-only private files")
    return True


def phone_push(root, name):
    """Apple's and Google's push keys, for running chats on phones. Either may be missing."""
    path = root / name / "api.env"
    settings = read_env(path) if path.exists() else {}
    files = {"ZUSE_APNS_KEY_FILE": "apple.p8", "ZUSE_FCM_ACCOUNT_FILE": "google-account.json",
             "ZUSE_FCM_CLIENT_FILE": "google-services.json"}
    needs = {"ZUSE_APNS_KEY_FILE": ("ZUSE_APNS_KEY_ID", "ZUSE_APNS_TEAM_ID"),
             "ZUSE_FCM_ACCOUNT_FILE": ("ZUSE_FCM_CLIENT_FILE",), "ZUSE_FCM_CLIENT_FILE": ("ZUSE_FCM_ACCOUNT_FILE",)}
    named = [key for key in files if settings.get(key, "").strip()]
    for key in named:
        if settings[key] != f"/run/zuse/phone-push/{files[key]}":
            raise ValueError("Use the API-only phone push mount paths")
        if any(not settings.get(other, "").strip() for other in needs[key]):
            raise ValueError(f"{key} also needs {' and '.join(needs[key])}")
        secret = root / name / "phone-push" / files[key]
        if not secret.is_file() or secret.is_symlink() or not api_secret_is_readable(secret.stat()):
            raise ValueError("Phone push keys must be UID10001 mode0400 or root:GID10001 mode0440 regular files")
    return bool(named)


def signal_directory_is_private(metadata):
    return metadata.st_uid == 10001 and metadata.st_mode & 0o777 == 0o700


def account_events(root, name, runtime):
    if runtime.get("ZUSE_CLOUD_ACCOUNT_EVENTS") != "true":
        return False
    directory = root / name / "event-signals"
    if not directory.is_dir() or directory.is_symlink():
        raise ValueError("Account events require a private environment signal directory")
    metadata = directory.stat()
    if not signal_directory_is_private(metadata):
        raise ValueError("Account event signal directory must be UID10001 mode0700")
    return True


def verification_scratch(root, name, settings):
    import importlib.util
    spec = importlib.util.spec_from_file_location("verification_scratch", HERE / "verification-scratch.py")
    scratch = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(scratch)
    return scratch.inspect(root, name, settings)


def relay(root, name):
    """What the relay needs of its environment: whose tickets it accepts."""
    settings = read_env(root / name / "relay.env")
    if not settings.get("ZUSE_RELAY_IMAGE", "").strip():
        raise ValueError("Set ZUSE_RELAY_IMAGE in relay.env")
    domain(settings.get("ZUSE_RELAY_DOMAIN", ""))
    runtime = read_env(root / name / "runtime.env")
    issuer = runtime.get("API_ISSUER", "").rstrip("/")
    if urlsplit(issuer).scheme != "https":
        raise ValueError("Configure API_ISSUER before the relay")
    key = json.loads(runtime.get("RELAY_MINT_PRIVATE_JWK") or "{}")
    if key.get("kty") != "OKP" or key.get("crv") != "Ed25519" or not key.get("x"):
        raise ValueError("Configure RELAY_MINT_PRIVATE_JWK before the relay")
    public = {part: key[part] for part in ("kty", "crv", "x")}
    return {**settings, "ZUSE_ENV": name, "ZUSE_CONFIG_DIR": str(root / name),
            "ZUSE_RELAY_ISSUER": issuer}, public


def relay_compose(root, name):
    settings, public = relay(root, name)
    process_env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("COMPOSE_", "ZUSE_"))} | settings
    # The public half only: the relay checks tickets and signs none.
    path = root / name / "relay-key.json"
    path.write_text(json.dumps(public))
    path.chmod(0o644)
    return ["docker", "compose", "--project-name", f"zuse-relay-{name}",
            "--file", str(HERE / "relay.yaml")], process_env


def compose(root, name):
    # Do not inherit caller variables that can override --env-file or Docker context.
    # DOCKER_HOST/context remain explicit Docker operator choices; Compose settings do not.
    process_env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("COMPOSE_", "ZUSE_"))}
    if name == "edge":
        settings = read_env(root / "edge.env")
        for key in ("PRODUCTION_RELAY_DOMAIN", "STAGING_RELAY_DOMAIN"):
            if settings.get(key):
                domain(settings[key])
        domain(settings["PRODUCTION_DOMAIN"])
        domain(settings["STAGING_DOMAIN"])
        if settings["PRODUCTION_DOMAIN"] == settings["STAGING_DOMAIN"]:
            raise ValueError("Ingress domains must differ")
        filename = "ingress.yaml"
        env_file = root / "edge.env"
    else:
        env_file = root / name / "deploy.env"
        settings = read_env(env_file)
        if settings.get("ZUSE_ENV") != name:
            raise ValueError("Environment identity does not match selected project")
        runtime = read_env(root / name / "runtime.env")
        url = runtime.get("ZUSE_CLOUD_DATABASE_URL", "")
        if url:
            identity = database_identity(url)
            other = "production" if name == "staging" else "staging"
            other_path = root / other / "runtime.env"
            other_url = read_env(other_path).get("ZUSE_CLOUD_DATABASE_URL", "") if other_path.exists() else ""
            if other_url and database_identity(other_url) == identity:
                # A shared Supabase database is safe only with explicitly isolated
                # schema search paths AND separate restricted login roles.
                other = "production" if name == "staging" else "staging"
                if not isolated_schema_url(url, name) or not isolated_schema_url(other_url, other):
                    raise ValueError("Staging and production require separate external databases or isolated schemas and roles")

        process_env["ZUSE_CONFIG_DIR"] = str(root / name)
        filename = "compose.yaml"
    # Explicitly mask shell values for every key read by Compose.
    for key in settings:
        process_env.pop(key, None)
    command = ["docker", "compose", "--env-file", str(env_file), "--project-name",
               f"zuse-{name}", "--file", str(HERE / filename)]
    if name != "edge" and verification_scratch(root, name, settings) is not None:
        command += ["--file", str(HERE / "verification-scratch.yaml")]
    if name != "edge" and github_api(root, name, runtime):
        command += ["--file", str(HERE / "github-api.yaml")]
    if name != "edge" and phone_push(root, name):
        command += ["--file", str(HERE / "phone-push.yaml")]
    if name != "edge" and account_events(root, name, runtime):
        command += ["--file", str(HERE / "account-events.yaml")]
    if name != "edge" and authority_enabled(runtime):
        command += ["--profile", "authority"]
    if name != "edge" and automations_enabled(runtime):
        # Without this worker nothing scheduled ever fires.
        command += ["--profile", "automations"]
    if name != "edge" and entitled(runtime):
        # Paid usage must be settled and exported wherever every account may allocate.
        command += ["--profile", "billing"]
    return command, process_env


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config-root", type=Path, default=Path("/etc/zuse/cloud"))
    commands = parser.add_subparsers(dest="command", required=True)
    init = commands.add_parser("init", help="Generate private config; does not create any cloud resources")
    init.add_argument("--production-domain", required=True)
    init.add_argument("--staging-domain", required=True)
    init.add_argument("--image", required=True)
    for action in ("check", "up", "stop", "status", "logs"):
        cmd = commands.add_parser(action)
        cmd.add_argument("environment", choices=(*ENVIRONMENTS, "edge", *RELAYS))
    args = parser.parse_args()
    root = args.config_root.resolve()
    if args.command == "init":
        initialize(root, args.production_domain, args.staging_domain, args.image)
        print(f"Created private environment files under {root}. Configure external DB, auth and keys before starting services.")
        return
    is_relay = args.environment in RELAYS
    if is_relay:
        command, process_env = relay_compose(root, args.environment.removeprefix("relay-"))
    else:
        if args.command in ("check", "up") and args.environment != "edge":
            require_shared_model_settings(root, args.environment)
        command, process_env = compose(root, args.environment)
    operations = {
        "check": ["config", "--quiet"],
        "up": ["up", "--detach", "--wait", "--wait-timeout", "180"],
        "stop": ["stop"],
        "status": ["ps"],
        "logs": ["logs", "--tail", "100", "--follow"],
    }
    if args.command == "up" and args.environment in ENVIRONMENTS:
        runtime = read_env(root / args.environment / "runtime.env")
        if not runtime.get("ZUSE_CLOUD_DATABASE_URL"):
            raise ValueError("Configure the external Postgres URL before starting services")
        if runtime.get("WORKOS_CLIENT_ID", "").startswith("REPLACE_"):
            raise ValueError("Configure environment-specific WorkOS settings before starting services")
        if not runtime.get("CLOUD_DATA_ENCRYPTION_KEY") or not runtime.get("RELAY_MINT_PRIVATE_JWK"):
            raise ValueError("Configure runtime encryption and signing keys before starting services")
        if runtime.get("API_ISSUER", "").startswith("REPLACE_"):
            raise ValueError("Configure the matching control-plane ticket issuer before starting services")
    if args.command == "up" and args.environment in ENVIRONMENTS:
        worker = read_env(root / args.environment / "worker.env")
        if not any(worker.get(key) for key in PROVIDER_KEYS):
            raise ValueError("Configure at least one worker provider key before starting services")
        # Preflight must never drain an allocation, deletion or credential operation.
        subprocess.run(command + ["run", "--rm", "--no-deps", "worker", "worker", "--check"], env=process_env, check=True)
        if authority_enabled(runtime):
            subprocess.run(command + ["run", "--rm", "--no-deps", "auth-worker", "auth-worker", "--check"],
                           env=process_env, check=True)
    subprocess.run(command + operations[args.command], env=process_env, check=True)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        # Never print expanded Compose configuration or connection strings.
        if isinstance(error, subprocess.CalledProcessError):
            sys.exit(error.returncode)
        if isinstance(error, KeyError):
            sys.exit("Required deployment setting is missing")
        sys.exit(str(error))

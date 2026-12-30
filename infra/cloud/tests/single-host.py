"""Deployment isolation checks. COMPOSE_TEST_BIN enables real Compose rendering."""
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from unittest.mock import patch

MODULE = Path(__file__).resolve().parents[1] / "single-host" / "deploy.py"
spec = importlib.util.spec_from_file_location("single_host", MODULE)
deploy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(deploy)


def provider_keys():
    """Every ProviderId::api_key_env value, read from the Rust source of truth."""
    source = (Path(__file__).resolve().parents[3] / "crates/protocol/src/cloud_computers.rs").read_text()
    body = source[source.index("fn api_key_env"):]
    keys = re.findall(r'Self::\w+ => "([A-Z0-9_]+)"', body[:body.index("\n    }\n")])
    assert "PRIZED_API_KEY" in keys and len(keys) == len(set(keys)) >= 5, keys
    return keys


def model_settings():
    """Every setting `inference::Models::from_env` reads, from the Rust source."""
    source = Path(__file__).resolve().parents[3] / "crates/cloud/src"
    credits = (source / "inference/mod.rs").read_text()
    credits = credits[credits.index("fn from_env() -> anyhow::Result<Option<Self>>"):]
    names = re.findall(r'env::var\("([A-Z0-9_]+)"\)', credits[:credits.index("\n    }\n")])
    for path in ("boundless/mod.rs", "boundless/coverage.rs"):
        names += re.findall(r'pub const \w+_ENV: &str = "([A-Z0-9_]+)"', (source / path).read_text())
    assert "ZUSE_INFERENCE_MODELS" in names and "BOUNDLESS_UNLIMITED_MODELS" in names, names
    return names


def services(path):
    """The text of each service in a Compose file."""
    body = path.read_text().split("\nservices:\n" if "\nservices:\n" in path.read_text() else "services:\n")[1]
    body = re.split(r"\n(?=\S)", body)[0]
    parts = re.split(r"(?m)^  ([a-z-]+):$", body)
    return dict(zip(parts[1::2], parts[2::2]))


class SingleHostTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / "private"
        deploy.initialize(self.root, "api.example.com", "stage.example.com", "example/cloud:commit")
        for name in deploy.ENVIRONMENTS:
            path = self.root / name / "runtime.env"
            path.write_text(path.read_text().replace("ZUSE_CLOUD_DATABASE_URL=\n",
                f"ZUSE_CLOUD_DATABASE_URL=postgresql://user:secret@db.example.com/zuse_{name}?sslmode=verify-full\n"))

    def test_private_config_and_no_overwrite(self):
        for name in deploy.ENVIRONMENTS:
            self.assertEqual((self.root / name / "runtime.env").stat().st_mode & 0o777, 0o600)
            self.assertNotIn("POSTGRES_PASSWORD", deploy.read_env(self.root / name / "deploy.env"))
        before = (self.root / "production" / "runtime.env").read_bytes()
        with self.assertRaises(ValueError):
            deploy.initialize(self.root, "api.example.com", "stage.example.com", "new:release")
        self.assertEqual(before, (self.root / "production" / "runtime.env").read_bytes())

    def test_startup_preflight_never_drains_jobs_and_accepts_other_providers(self):
        runtime = self.root / "staging" / "runtime.env"
        runtime.write_text(runtime.read_text().replace(
            "WORKOS_CLIENT_ID=REPLACE_WITH_ENVIRONMENT_CLIENT_ID", "WORKOS_CLIENT_ID=client_fixture"
        ).replace("API_ISSUER=REPLACE_WITH_CONTROL_PLANE_ISSUER", "API_ISSUER=https://stage.example.com")
            + "\nCLOUD_DATA_ENCRYPTION_KEY=fixture\nRELAY_MINT_PRIVATE_JWK=fixture\n")
        worker = self.root / "staging" / "worker.env"
        template = worker.read_text()
        # Any single provider is enough; none requires a Boxd credential.
        for key in provider_keys():
            with self.subTest(key=key):
                self.assertIn(f"\n{key}=\n", template)
                worker.write_text(template.replace(f"\n{key}=\n", f"\n{key}=fixture\n"))
                with patch("sys.argv", [str(MODULE), "--config-root", str(self.root), "up", "staging"]), \
                        patch.object(deploy.subprocess, "run") as run:
                    deploy.main()
                commands = [call.args[0] for call in run.call_args_list]
                self.assertEqual(len(commands), 2)
                self.assertEqual(commands[0][-6:], ["run", "--rm", "--no-deps", "worker", "worker", "--check"])
                self.assertFalse(any("--once" in command for command in commands))
                self.assertIn("--detach", commands[1])
        worker.write_text(template)
        with patch("sys.argv", [str(MODULE), "--config-root", str(self.root), "up", "staging"]), \
                patch.object(deploy.subprocess, "run") as run, self.assertRaises(ValueError):
            deploy.main()
        run.assert_not_called()

    def test_github_secrets_are_api_only_and_readable_by_container_user(self):
        from types import SimpleNamespace
        self.assertTrue(deploy.api_secret_is_readable(SimpleNamespace(st_uid=10001,st_gid=10001,st_mode=0o400)))
        self.assertTrue(deploy.api_secret_is_readable(SimpleNamespace(st_uid=0,st_gid=10001,st_mode=0o440)))
        self.assertFalse(deploy.api_secret_is_readable(SimpleNamespace(st_uid=0,st_gid=0,st_mode=0o600)))
        self.assertFalse(deploy.api_secret_is_readable(SimpleNamespace(st_uid=10001,st_gid=10001,st_mode=0o444)))
        path=self.root / "staging" / "runtime.env"
        path.write_text(path.read_text()+"\nZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS=test-owner\n")
        with self.assertRaisesRegex(ValueError,"API-only"):
            deploy.compose(self.root,"staging")
        path.write_text(path.read_text().replace("ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS=test-owner", ""))
        api=self.root / "staging" / "api.env"
        api.write_text("ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS=test-owner\nGITHUB_APP_ID=123\nGITHUB_APP_SLUG=staging\nGITHUB_APP_CLIENT_ID=client\nZUSE_CLOUD_GITHUB_ORIGIN=https://stage.example.com\nGITHUB_APP_PRIVATE_KEY_FILE=/run/zuse/github/app.pem\nGITHUB_APP_CLIENT_SECRET_FILE=/run/zuse/github/oauth-client-secret\nGITHUB_WEBHOOK_SECRET_FILE=/run/zuse/github/webhook-secret\n")
        directory=self.root / "staging" / "github-api";directory.mkdir()
        for name in ("app.pem","oauth-client-secret","webhook-secret"):
            secret=directory/name;secret.write_text("fixture");secret.chmod(0o400)
        with patch.object(deploy,"api_secret_is_readable",return_value=True):
            command,_=deploy.compose(self.root,"staging")
        self.assertIn(str(deploy.HERE/"github-api.yaml"),command)
        production,_=deploy.compose(self.root,"production")
        self.assertNotIn(str(deploy.HERE/"github-api.yaml"),production)

    def test_phone_push_keys_are_complete_and_mounted_for_the_api_only(self):
        push = str(deploy.HERE / "phone-push.yaml")
        self.assertNotIn(push, deploy.compose(self.root, "staging")[0])
        api = self.root / "staging" / "api.env"
        api.write_text("ZUSE_APNS_KEY_FILE=/run/zuse/phone-push/apple.p8\nZUSE_APNS_KEY_ID=KEY\n")
        with self.assertRaisesRegex(ValueError, "ZUSE_APNS_TEAM_ID"):
            deploy.compose(self.root, "staging")
        api.write_text(api.read_text() + "ZUSE_APNS_TEAM_ID=TEAM\n")
        with self.assertRaisesRegex(ValueError, "mode0400"):
            deploy.compose(self.root, "staging")
        directory = self.root / "staging" / "phone-push"; directory.mkdir()
        (directory / "apple.p8").write_text("fixture")
        with patch.object(deploy, "api_secret_is_readable", return_value=True):
            self.assertIn(push, deploy.compose(self.root, "staging")[0])
        self.assertNotIn(push, deploy.compose(self.root, "production")[0])

    def test_shell_cannot_redirect_environment_and_shared_database_is_rejected(self):
        with patch.dict(os.environ, {"ZUSE_ENV": "production", "APP_MEMORY": "99g",
                                     "COMPOSE_PROFILES": "billing", "COMPOSE_FILE": "/unexpected.yaml"}):
            command, env = deploy.compose(self.root, "staging")
        self.assertIn("zuse-staging", command)
        for key in ("ZUSE_ENV", "APP_MEMORY", "COMPOSE_PROFILES", "COMPOSE_FILE"):
            self.assertNotIn(key, env)
        self.assertEqual(env["ZUSE_CONFIG_DIR"], str(self.root / "staging"))
        path = self.root / "staging" / "runtime.env"
        path.write_text(path.read_text().replace("zuse_staging", "zuse_production").replace("user:secret", "different:password"))
        with self.assertRaisesRegex(ValueError, "separate external databases"):
            deploy.compose(self.root, "staging")

    def test_same_database_requires_distinct_expected_schemas_and_roles(self):
        for name in deploy.ENVIRONMENTS:
            path = self.root / name / "runtime.env"
            text = path.read_text()
            lines = [line for line in text.splitlines() if not line.startswith("ZUSE_CLOUD_DATABASE_URL=")]
            lines.append(f"ZUSE_CLOUD_DATABASE_URL=postgresql://zuse_cloud_{name}:secret@db.example.com/postgres?sslmode=verify-full&options=-csearch_path%3Dzuse_{name}%2Cpg_catalog")
            path.write_text("\n".join(lines) + "\n")
        deploy.compose(self.root, "staging")
        path = self.root / "staging" / "runtime.env"
        path.write_text(path.read_text().replace("zuse_cloud_staging:", "zuse_cloud_production:"))
        with self.assertRaises(ValueError):
            deploy.compose(self.root, "staging")

    def test_entitled_policy_requires_github_and_authority_and_refuses_staging_pins(self):
        path = self.root / "production" / "runtime.env"
        self.assertIn("ZUSE_CLOUD_ACCESS_POLICY=allowlist\n", path.read_text())
        command, _ = deploy.compose(self.root, "production")
        self.assertNotIn("--profile", command)
        path.write_text(path.read_text().replace("ZUSE_CLOUD_ACCESS_POLICY=allowlist\n",
                                               "ZUSE_CLOUD_ACCESS_POLICY=open\n"))
        with self.assertRaisesRegex(ValueError, "allowlist or entitled"):
            deploy.compose(self.root, "production")
        path.write_text(path.read_text().replace("ZUSE_CLOUD_ACCESS_POLICY=open\n",
                                               "ZUSE_CLOUD_ACCESS_POLICY=entitled\n"))
        # Every account may connect GitHub: the App configuration is mandatory.
        with self.assertRaisesRegex(ValueError, "Native GitHub API configuration is incomplete"):
            deploy.compose(self.root, "production")
        api = self.root / "production" / "api.env"
        api.write_text("GITHUB_APP_ID=123\nGITHUB_APP_SLUG=production\nGITHUB_APP_CLIENT_ID=client\nZUSE_CLOUD_GITHUB_ORIGIN=https://api.example.com\nGITHUB_APP_PRIVATE_KEY_FILE=/run/zuse/github/app.pem\nGITHUB_APP_CLIENT_SECRET_FILE=/run/zuse/github/oauth-client-secret\nGITHUB_WEBHOOK_SECRET_FILE=/run/zuse/github/webhook-secret\n")
        directory = self.root / "production" / "github-api"; directory.mkdir()
        for name in ("app.pem", "oauth-client-secret", "webhook-secret"):
            secret = directory / name; secret.write_text("fixture"); secret.chmod(0o400)
        with patch.object(deploy, "api_secret_is_readable", return_value=True):
            command, _ = deploy.compose(self.root, "production")
        self.assertIn(str(deploy.HERE / "github-api.yaml"), command)
        self.assertEqual(command[-4:], ["--profile", "authority", "--profile", "billing"])
        # Staging keeps its allowlists.
        staging, _ = deploy.compose(self.root, "staging")
        self.assertNotIn("--profile", staging)
        path.write_text(path.read_text() + "ZUSE_CLOUD_STAGING_BASE_PIN={}\n")
        with self.assertRaisesRegex(ValueError, "staging base pin"):
            deploy.compose(self.root, "production")

    def test_the_relay_is_its_own_project_and_never_gets_the_private_key(self):
        path = self.root / "staging" / "runtime.env"
        lines = [line for line in path.read_text().splitlines()
                 if not line.startswith(("API_ISSUER=", "RELAY_MINT_PRIVATE_JWK="))]
        key = {"kty": "OKP", "crv": "Ed25519", "x": "public-half", "d": "private-half"}
        path.write_text("\n".join([*lines, "API_ISSUER=https://stage.example.com",
                                   "RELAY_MINT_PRIVATE_JWK=" + json.dumps(key)]) + "\n")
        settings = self.root / "staging" / "relay.env"
        settings.write_text("ZUSE_RELAY_IMAGE=example/relay:commit\nZUSE_RELAY_DOMAIN=relay.example.com\n")
        command, env = deploy.relay_compose(self.root, "staging")
        self.assertIn("zuse-relay-staging", command)
        written = json.loads((self.root / "staging" / "relay-key.json").read_text())
        self.assertEqual(written, {"kty": "OKP", "crv": "Ed25519", "x": "public-half"})
        self.assertNotIn("private-half", json.dumps(env))
        self.assertEqual(env["ZUSE_RELAY_ISSUER"], "https://stage.example.com")
        settings.write_text("ZUSE_RELAY_IMAGE=example/relay:commit\nZUSE_RELAY_DOMAIN=https://relay\n")
        with self.assertRaises(ValueError):
            deploy.relay_compose(self.root, "staging")

    def test_automations_flag_runs_the_automation_worker(self):
        # 2026-12-17: hosts never ran the worker, so no automation ever fired.
        path = self.root / "staging" / "runtime.env"
        self.assertIn("ZUSE_AUTOMATIONS_ENABLED=false\n", path.read_text())
        command, _ = deploy.compose(self.root, "staging")
        self.assertNotIn("automations", command)
        path.write_text(path.read_text().replace("ZUSE_AUTOMATIONS_ENABLED=false\n",
                                               "ZUSE_AUTOMATIONS_ENABLED=true\n"))
        command, _ = deploy.compose(self.root, "staging")
        self.assertEqual(command[-2:], ["--profile", "automations"])
        production, _ = deploy.compose(self.root, "production")
        self.assertNotIn("automations", production)
        # The binaries only accept "true"; "1" would leave automations off silently.
        path.write_text(path.read_text().replace("ZUSE_AUTOMATIONS_ENABLED=true\n",
                                               "ZUSE_AUTOMATIONS_ENABLED=1\n"))
        with self.assertRaisesRegex(ValueError, "ZUSE_AUTOMATIONS_ENABLED"):
            deploy.compose(self.root, "staging")

    def test_every_process_that_starts_computers_knows_the_transcript_storage(self):
        # 2026-12-27: the automation worker did not, so it refused every wake
        # of a computer that keeps its transcript there.
        hosted = services(deploy.HERE / "compose.yaml")
        for name in ("api", "worker", "automation-worker"):
            self.assertIn("path: ${ZUSE_CONFIG_DIR:?}/storage.env\n        format: raw", hosted[name], name)

    def test_every_process_gets_the_same_model_settings(self):
        # 2026-12-24: only the API had them. Whenever the worker was the first
        # to take a waiting message on a credit model, it refused it for good.
        self.assertEqual(sorted(deploy.MODEL_SETTINGS), sorted(model_settings()))
        hosted = services(deploy.HERE / "compose.yaml")
        self.assertLessEqual({"api", "worker", "automation-worker"}, set(hosted))
        for name, text in hosted.items():
            self.assertIn("path: ${ZUSE_CONFIG_DIR:?}/runtime.env\n        format: raw", text, name)
        for name, text in services(deploy.HERE.parent / "compose.yaml").items():
            self.assertIn("env_file:\n      - path: .env\n", text, name)
        self.assertIn("\n# BOUNDLESS_INFERENCE_KEY=\n", (self.root / "staging" / "runtime.env").read_text())

        def run(action):
            with patch("sys.argv", [str(MODULE), "--config-root", str(self.root), action, "staging"]), \
                    patch.object(deploy.subprocess, "run") as ran:
                deploy.main()
            return ran
        runtime = self.root / "staging" / "runtime.env"
        for key in deploy.MODEL_SETTINGS:
            for filename in ("api.env", "worker.env", "storage.env"):
                path = self.root / "staging" / filename
                before = path.read_text() if path.exists() else ""
                path.write_text(before + f"{key}=not-to-be-printed\n")
                for action in ("check", "up"):
                    with self.subTest(key=key, file=filename, action=action), \
                            patch.object(deploy.subprocess, "run") as ran, \
                            patch("sys.argv", [str(MODULE), "--config-root", str(self.root), action, "staging"]), \
                            self.assertRaisesRegex(ValueError, f"Move {key} from {filename} to runtime.env") as refused:
                        deploy.main()
                    ran.assert_not_called()
                    self.assertNotIn("not-to-be-printed", str(refused.exception))
                # What runs already can still be looked at and stopped.
                run("status").assert_called_once()
                path.write_text(before)
        runtime.write_text(runtime.read_text() + "".join(f"{key}=fixture\n" for key in deploy.MODEL_SETTINGS))
        run("check").assert_called_once()


if __name__ == "__main__":
    unittest.main()

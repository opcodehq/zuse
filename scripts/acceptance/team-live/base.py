"""Prepare and sign the acceptance base using its installed runtime and CLI."""

import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time

from services import run


def quote(path):
    return "'" + str(path).replace("'", "'\\''") + "'"


def write_json(path, value):
    path.write_text(json.dumps(value, sort_keys=True, separators=(",", ":")))


def prepare_cli(root, guest):
    source = os.environ.get("ZUSE_LOCAL_GH_BINARY") or os.environ.get("CONDUCTOR_REAL_GH_PATH") or shutil.which("gh")
    if not source:
        raise RuntimeError("Set ZUSE_LOCAL_GH_BINARY to the installed GitHub CLI executable")
    for name in ("libexec", "bin"):
        (root / name).mkdir(parents=True, exist_ok=True)
    binary = root / "libexec/gh"
    staged = binary.with_suffix(".tmp")
    shutil.copyfile(source, staged)
    staged.chmod(0o500)
    staged.replace(binary)
    wrapper = root / "bin/gh"
    wrapper.write_text(f'#!/bin/sh\nexec {quote(guest)} github-from-profile "$@"\n')
    wrapper.chmod(0o700)
    profile = root / "profile.sh"
    profile.write_text(f'export PATH={quote(root / "bin")}:"$PATH"\n')
    profile.chmod(0o644)


def register(env, cloud):
    root = Path(env["ZUSE_LOCAL_GH_ROOT"])
    guest = Path(env["ZUSE_LOCAL_GUEST_BINARY"])
    prepare_cli(root, guest)
    runtime = json.loads(run(str(guest), "runtime-capabilities", env=env))
    github_cli = json.loads(run(str(guest), "local-github-cli-receipt", env=env))
    digest = run("sha256sum", env["ZUSE_AUTH_CLAUDE_BINARY"]).decode().split()[0]
    catalog = json.loads(run(str(cloud), "print-claude-base-catalog", env=env))
    # Whether this run's computers sleep with their memory, as the provider in
    # production does, or only with their disk (`disk`): the server sleeps
    # them, and the runtime parks, differently. The newest base is the one new
    # computers use, so each start of the stack registers its own.
    memory = "ZUSE_LOCAL_COMPUTER" in env and os.environ.get("ZUSE_TEAM_LIVE_SLEEP", "memory") == "memory"
    identity = hashlib.sha256(json.dumps([runtime, github_cli, digest, catalog, memory, time.time()],
                                         sort_keys=True).encode()).hexdigest()
    release_id = "team-live-v2-" + identity[:16]
    release = {
        "provider": "boxd", "releaseId": release_id, "artifactId": "team-live",
        "architecture": "x86_64",
        "capabilities": {"id": "boxd", "configured": True, "managedBaseReady": True,
                         "commandAdmissionVersion": runtime["commandAdmissionVersion"],
                         "preservesDisk": True, "preservesMemory": memory, "supportsSnapshots": False,
                         "supportsDocker": False, "sizes": [{"id": "default", "label": "Standard",
                            "vcpus": 2, "memoryMib": 2048, "diskGib": 20}]},
        "harnesses": [{"agent": "claude", "version": "2.1.228", "sha256": digest, "catalog": catalog}],
        "manifest": {"managedBase": True, "version": 1, "buildId": release_id,
                     "templateVersion": "fixture-v2", "configurationDigest": "team-live", "planDigest": identity,
                     "runtimeRpcProtocol": "zuse-rpc-v1", "rustRuntimeStorageFormat": "zuse-rust-engine-v1",
                     "rustRuntimeSupervisorVersion": 1, "rustSessionCommandVersion": 1,
                     "rustRepositoryFetchVersion": 1, "rustEnvironmentRecipeVersion": 1,
                     "rustLaunchModelConfigVersion": 1, "rustLaunchAssetsVersion": 1,
                     "rustGithubCredentialsVersion": 1, "rustOrganizationExecutionVersion": 1,
                     "rustGithubCliVersion": 1, "rustSlackVersion": 2, "githubCli": github_cli,
                     "rustCommandAdmissionVersion": runtime["commandAdmissionVersion"], "commandAdmission": runtime,
                     **({"rustMemorySleepVersion": 1} if memory else {}),
                     "rustWorkloadSecretsVersion": 1, "credentialsRemoved": True, "repositories": []},
    }
    report = Path(env["ZUSE_LOCAL_BASE_REPORT"])
    key = report.with_name("local-base-signing.pem")
    if not key.exists():
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(key)], check=True)
    public = run("openssl", "pkey", "-in", str(key), "-pubout", "-outform", "DER")
    Path(env["ZUSE_LOCAL_BASE_PUBLIC_KEY"]).write_bytes(public[-32:])
    write_json(report, {"schema": 1, "release": release})
    subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(key),
                    "-in", str(report), "-out", env["ZUSE_LOCAL_BASE_SIGNATURE"]], check=True)
    release["certificationReportSha256"] = hashlib.sha256(report.read_bytes()).hexdigest()
    manifest = report.with_name("local-base-v2.json")
    write_json(manifest, release)
    subprocess.run([str(cloud), "register-managed-base", "--release", str(manifest)], env=env, check=True)
    register_runtime(env, cloud, guest, runtime, key, report)


def register_runtime(env, cloud, guest, runtime, key, report):
    """Register the stack's own runtime as the stable release, signed with the
    base key, so what a release advertises at bootstrap (Intern launch and the
    rest) is on offer. Computers already run it, so none is ever updated."""
    version = run(str(guest), "--version", env=env).decode().split()[-1]
    signed = {"sha256": runtime["runtimeSha256"], "version": version, "architecture": "x86_64",
              "storageFormats": [runtime["storageFormat"]]}
    # The signature covers these keys in this order, as compact JSON.
    payload = report.with_name("local-runtime-release.signing")
    payload.write_bytes(b"zuse-runtime-release-v1\n"
                        + json.dumps(signed, separators=(",", ":")).encode())
    signature = run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(key), "-in", str(payload))
    release = report.with_name("local-runtime-release.json")
    write_json(release, {
        "release": signed, "signature": base64.b64encode(signature).decode(),
        "capabilities": runtime,
        "bootstrapCapabilities": json.loads(run(str(guest), "bootstrap-capabilities", env=env)),
        # No artifact is stored: nothing ever downloads this release.
        "compressedSizeBytes": 1})
    subprocess.run([str(cloud), "register-runtime-release", "--release", str(release),
                    "--state", "stable"], env=env, check=True)

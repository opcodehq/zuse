"""Packaging contracts; these fixtures do not establish native runtime acceptance."""
import importlib.util
import hashlib
import json
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
import zipfile
from unittest.mock import patch


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


package = load("package", "package.py")
installer = load("installer", "install-linux.py")


class PackagingTests(unittest.TestCase):
    def setUp(self):
        # Signing tests opt in explicitly; a signing-configured shell must not
        # make the fixture builds call codesign.
        environment = patch.dict(os.environ)
        environment.start()
        self.addCleanup(environment.stop)
        for key in ("ZUSE_MACOS_SIGN_IDENTITY", "ZUSE_MACOS_KEYCHAIN", "APPLE_ID",
                    "APPLE_APP_SPECIFIC_PASSWORD", "APPLE_TEAM_ID"):
            os.environ.pop(key, None)
        self.temporary = tempfile.TemporaryDirectory(prefix="zuse package's ")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.source = self.root / "source"
        self.source.mkdir()
        # Minimal, format-labelled inputs exercise assembly, never app execution.
        self.binaries = []
        for name in package.BINS:
            binary = self.source / package.built(name)
            binary.write_bytes(b"\x7fELF\x02\x01" + bytes(12) + struct.pack("<H", 62) + bytes(12))
            self.binaries.append(binary)
        self.assets = self.source / "assets"
        self.assets.mkdir()
        (self.assets / "index.html").write_text('<html><script src="app.js"></script></html>')
        (self.assets / "app.js").write_text("// fixture")
        (self.assets / "app.wasm").write_bytes(b"\0asm\1\0\0\0")
        self.destination = self.root / "extracted package"

    def assemble(self, system="linux"):
        package.assemble(self.destination, self.binaries, self.assets, system,
                         "x86_64", "0.25.0", {"inputs": "test fixture"})

    def test_update_installer_embedded_entrypoint_preserves_install_locations(self):
        self.assemble()
        data, bin_dir = self.root / "custom data", self.root / "custom bin"
        profile = self.root / "profile"
        profile.mkdir()
        (profile / "keep").write_text("profile")
        environment = dict(os.environ, XDG_DATA_HOME=str(data), ZUSE_BIN_HOME=str(bin_dir))
        # Exercise the updater's embedded installer entrypoint on either host;
        # this simulates platform detection and does not execute ELF fixtures.
        embedded = ("import platform\nplatform.system = lambda: 'Linux'\n"
                    "platform.machine = lambda: 'x86_64'\n"
                    + Path(installer.__file__).read_text())
        command = [sys.executable, "-c", embedded, "--package", str(self.destination)]
        subprocess.run(command, env=environment, check=True, capture_output=True)
        first = (bin_dir / "zuse").resolve()
        owner = first.parent.parent
        marker = json.loads((owner / ".installed-by-zuse").read_text())
        self.assertEqual(marker, {"format": 2, "data_home": str(data.resolve()),
                                  "bin_home": str(bin_dir.resolve())})
        self.destination = self.root / "next package"
        self.assemble()
        command[-1] = str(self.destination)
        subprocess.run(command + ["--verify-only"], env=environment, check=True, capture_output=True)
        self.assertEqual((bin_dir / "zuse").resolve(), first)
        subprocess.run(command, env=environment, check=True, capture_output=True)
        active = (bin_dir / "zuse").resolve()
        self.assertNotEqual(active, first)
        self.assertTrue(first.is_file())
        self.assertEqual((profile / "keep").read_text(), "profile")
        (self.destination / "libexec/web/app.js").write_text("tampered")
        failed = subprocess.run(command, env=environment, capture_output=True, text=True)
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn("checksum mismatch", failed.stderr)
        self.assertEqual((bin_dir / "zuse").resolve(), active)

    def test_install_upgrade_and_uninstall_preserve_profiles_and_unrelated_files(self):
        self.assemble()
        data, bin_dir = self.root / "user's data", self.root / "user's bin"
        profile = self.root / ".zuse-native"
        profile.mkdir()
        (profile / "keep").write_text("profile")
        installer.install(self.destination, data, bin_dir)
        first = (bin_dir / "zuse").resolve()
        self.assertTrue(first.is_file())
        with self.assertRaisesRegex(ValueError, "already installed"):
            installer.install(self.destination, data, bin_dir)
        # A new, verified package activates without removing the old package.
        original = self.destination
        self.destination = self.root / "second package"
        self.assemble()
        installer.install(self.destination, data, bin_dir)
        self.assertNotEqual((bin_dir / "zuse").resolve(), first)
        self.assertTrue(first.is_file())
        (bin_dir / "zuse-relay").unlink()
        (bin_dir / "zuse-relay").write_text("unrelated replacement")
        installer.uninstall(data, bin_dir)
        self.assertFalse((bin_dir / "zuse").is_symlink())
        self.assertEqual((bin_dir / "zuse-relay").read_text(), "unrelated replacement")
        self.assertEqual((profile / "keep").read_text(), "profile")
        self.assertTrue(original.is_dir())

    def test_collision_preflight_leaves_all_links_untouched(self):
        self.assemble()
        data, bin_dir = self.root / "data", self.root / "bin"
        bin_dir.mkdir()
        (bin_dir / "zuse-relay").write_text("owned by user")
        with self.assertRaisesRegex(ValueError, "not installed"):
            installer.install(self.destination, data, bin_dir)
        self.assertFalse((bin_dir / "zuse").exists())
        self.assertFalse(data.exists())


    def test_macos_signing_helpers_before_bundle_then_notarize_and_staple(self):
        app = self.root / "Zuse.app"
        calls = []

        def run(command, **options):
            calls.append(command)
            stdout = json.dumps({"id": "submission", "status": "Accepted"})
            return subprocess.CompletedProcess(command, 0, stdout=stdout)

        self.assertFalse(package.sign_macos(app, run))
        self.assertEqual(calls, [])
        environment = {"ZUSE_MACOS_SIGN_IDENTITY": "Developer ID Application: Test (TEAM)",
                       "APPLE_ID": "dev@example.com", "APPLE_APP_SPECIFIC_PASSWORD": "secret",
                       "APPLE_TEAM_ID": "TEAM"}
        with patch.dict(os.environ, environment):
            self.assertTrue(package.sign_macos(app, run))
        signed = [command[-1] for command in calls if command[:2] == ["codesign", "--force"]]
        self.assertEqual(signed, [str(app / "Contents/MacOS/zuse-server"),
                                  str(app / "Contents/MacOS/zuse-relay"), str(app)])
        bundle = next(command for command in calls if command[-1] == str(app) and "--force" in command)
        self.assertIn("runtime", bundle)
        self.assertIn("--entitlements", bundle)
        tools = [command[1] if command[0] == "xcrun" else command[0] for command in calls]
        self.assertEqual(tools[-5:], ["ditto", "notarytool", "stapler", "stapler", "spctl"])

    def test_macos_parallel_dmg_and_cli_notarization_staples_both(self):
        app = self.root / "Zuse.app"
        cli = self.root / "zuse"
        dmg = self.root / "Zuse.dmg"
        calls = []

        def run(command, **options):
            calls.append(command)
            stdout = json.dumps({"id": "submission", "status": "Accepted"})
            return subprocess.CompletedProcess(command, 0, stdout=stdout)

        environment = {"ZUSE_MACOS_SIGN_IDENTITY": "Developer ID Application: Test (TEAM)",
                       "APPLE_ID": "dev@example.com", "APPLE_APP_SPECIFIC_PASSWORD": "secret",
                       "APPLE_TEAM_ID": "TEAM"}
        with patch.dict(os.environ, environment):
            self.assertTrue(package.notarize_macos_release(app, cli, dmg_path=dmg, run=run))
        notary_targets = [c[3] for c in calls if c[:3] == ["xcrun", "notarytool", "submit"]]
        self.assertEqual(len(notary_targets), 2)
        self.assertIn(str(dmg), notary_targets)
        self.assertTrue(any(target.endswith("zuse.zip") for target in notary_targets))
        stapled = [c[3] for c in calls if c[:3] == ["xcrun", "stapler", "staple"]]
        self.assertEqual(stapled, [str(dmg), str(app)])

    def test_reviewer_ships_beside_the_helpers_without_a_launcher(self):
        reviewer = self.source / "zuse-review"
        reviewer.write_bytes(self.binaries[0].read_bytes())
        package.assemble(self.destination, self.binaries, self.assets, "linux",
                         "x86_64", "0.25.0", {"inputs": "test fixture"}, reviewer=reviewer)
        self.assertTrue((self.destination / "libexec/zuse-review").is_file())
        self.assertTrue(os.access(self.destination / "libexec/zuse-review", os.X_OK))
        self.assertFalse((self.destination / "bin/zuse-review").exists())
        manifest = (self.destination / "manifest.json").read_text()
        self.assertIn("libexec/zuse-review", manifest)

    def test_windows_carries_the_linux_engine_with_its_digest(self):
        engine = self.source / "wsl-engine"
        engine.mkdir()
        elf = self.binaries[0].read_bytes()
        (engine / "zuse-cli").write_bytes(elf)
        (engine / "zuse-review").write_bytes(elf)
        windows = b"MZ" + bytes(58) + struct.pack("<I", 64) + b"PE\0\0" + struct.pack("<H", 0x8664)
        for binary in self.binaries:
            binary.write_bytes(windows)
        package.assemble(self.destination, self.binaries, self.assets, "windows", "x86_64", "0.25.0",
                         {"inputs": "test fixture"}, wsl_engine=engine)
        archive = self.destination / "wsl/engine.tar.gz"
        digest = (self.destination / "wsl/engine.tar.gz.sha256").read_text().strip()
        self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), digest)
        with tarfile.open(archive) as bundle:
            self.assertEqual({entry.name: entry.mode for entry in bundle},
                             {"zuse": 0o755, "zuse-review": 0o755, "release.json": 0o644})
        self.assertIn("wsl/engine.tar.gz", json.loads((self.destination / "manifest.json").read_text())["files"])
        # The digest names the installed engine, so repackaging must not change it.
        again = self.root / "again"
        package.bundle_wsl_engine(again, engine, "0.25.0")
        self.assertEqual((again / "engine.tar.gz").read_bytes(), archive.read_bytes())

    def test_wsl_engine_must_be_linux(self):
        engine = self.source / "wsl-engine"
        engine.mkdir()
        (engine / "zuse-cli").write_bytes(b"MZ" + bytes(58) + struct.pack("<I", 64) + b"PE\0\0" + struct.pack("<H", 0x8664))
        with self.assertRaisesRegex(ValueError, "Linux x86_64"):
            package.bundle_wsl_engine(self.root / "wsl", engine, "0.25.0")

    def test_reviewer_for_another_target_is_rejected(self):
        reviewer = self.source / "zuse-review"
        reviewer.write_bytes(b"\x7fELF\x02\x01" + bytes(12) + struct.pack("<H", 183) + bytes(12))
        with self.assertRaisesRegex(ValueError, "does not match"):
            package.assemble(self.destination, self.binaries, self.assets, "linux",
                             "x86_64", "0.25.0", {"inputs": "test fixture"}, reviewer=reviewer)

    def test_macos_signs_a_bundled_reviewer_with_the_helpers(self):
        app = self.root / "Zuse.app"
        (app / "Contents/MacOS").mkdir(parents=True)
        (app / "Contents/MacOS/zuse-review").write_bytes(b"")
        calls = []

        def run(command, **options):
            calls.append(command)
            return subprocess.CompletedProcess(command, 0, stdout="")

        with patch.dict(os.environ, {"ZUSE_MACOS_SIGN_IDENTITY": "identity"}):
            self.assertTrue(package.sign_macos(app, run))
        signed = [command[-1] for command in calls if command[:2] == ["codesign", "--force"]]
        self.assertEqual(signed, [str(app / "Contents/MacOS/zuse-server"),
                                  str(app / "Contents/MacOS/zuse-relay"),
                                  str(app / "Contents/MacOS/zuse-review"), str(app)])

    def test_macos_notarization_rejection_fails_the_package(self):
        def run(command, **options):
            stdout = json.dumps({"id": "submission", "status": "Invalid"})
            return subprocess.CompletedProcess(command, 0, stdout=stdout)

        environment = {"ZUSE_MACOS_SIGN_IDENTITY": "identity", "APPLE_ID": "id",
                       "APPLE_APP_SPECIFIC_PASSWORD": "password", "APPLE_TEAM_ID": "team"}
        with patch.dict(os.environ, environment), self.assertRaisesRegex(ValueError, "Invalid"):
            package.sign_macos(self.root / "Zuse.app", run)



    def test_release_version_rejects_wrong_base_and_path_characters_before_building(self):
        workspace = tomllib.loads((package.ROOT / "Cargo.toml").read_text())
        major, minor, _ = workspace["workspace"]["package"]["version"].split(".")
        wrong_base = f"{major}.{int(minor) + 1}.0-preview.1"
        for version in (wrong_base, "0.26.0-../../escape", "0.26.0-", "0.26.0-preview\n"):
            with self.subTest(version=version), patch.object(sys, "argv", ["package.py", "--version", version]), \
                    patch.object(package.subprocess, "run") as run, self.assertRaises(SystemExit):
                package.main()
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()

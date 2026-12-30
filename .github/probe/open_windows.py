"""Opens the built app on the runner's own desktop, with private data and no network, and photographs it."""
import json, os, pathlib, subprocess, sys, time
from PIL import ImageGrab
pictures = pathlib.Path("pictures"); pictures.mkdir(exist_ok=True)
files = {f.name: f.resolve() for f in pathlib.Path("app").rglob("*.exe")}
print("built:", {n: f.stat().st_size >> 20 for n, f in files.items()}, "MB")
data = pathlib.Path(os.environ["RUNNER_TEMP"]) / "zuse-data"; data.mkdir()
(data / "ui-settings.json").write_text(json.dumps({"workspaceOnboardingCompleted": True, "tourCompleted": True, "setupChecklists": {"local": True}}))
off = "http://127.0.0.1:9"
env = {**os.environ, "ZUSE_DATA_DIR": str(data), "ZUSE_HARNESS": "mock", "ZUSE_API_URL": off, "ZUSE_CLOUD_API_URL": off, "ZUSE_EDGE_URL": off,
       "ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP": "1", "ZUSE_ANALYTICS_ENABLED": "0", "ZUSE_AUTO_UPDATE": "0"}
print("version:", subprocess.run([files["zuse-cli.exe"], "--version"], capture_output=True, text=True, env=env, timeout=60).stdout.strip())
log = open(pictures / "app.log", "w")
app = subprocess.Popen([files["zuse.exe"], "app"], env=env, stdout=log, stderr=subprocess.STDOUT)
for n in range(1, 5):
    time.sleep(12)
    ImageGrab.grab().save(pictures / f"{n}.png")
    print(f"after {n * 12}s: {'running' if app.poll() is None else f'ended with {app.returncode}'}")
doctor = subprocess.run([files["zuse-cli.exe"], "doctor"], capture_output=True, text=True, env=env, timeout=90, encoding="utf-8", errors="replace")
(pictures / "doctor.txt").write_text(doctor.stdout + doctor.stderr, encoding="utf-8"); print("doctor: exit", doctor.returncode)
alive = app.poll() is None
app.kill(); log.close()
sys.exit(0 if alive else 1)

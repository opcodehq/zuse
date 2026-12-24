"""Runs one part of PhoneWalk and prints only its own result words."""
import base64, json, os, subprocess, sys, time, urllib.request, ssl

part, folder = sys.argv[1], os.environ["SCREENS"]
staging = part.startswith("testStaging")
port = 28443 if staging else 28444
results = os.path.join(folder, "results.txt")


def piece(value):
    return base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip("=")


# Made up: nobody accepts it. The proxy puts the real one in its place.
claims = {"sub": "phone", "exp": 4102444800}
account = {"access_token": f"{piece({'alg': 'none'})}.{piece(claims)}.none", "refresh_token": "none"}
passed = {"SCREENS": folder, "ACCOUNT": json.dumps(account), "API": f"https://localhost:{port}"}
if staging:
    title = subprocess.run([sys.executable, "apps/ios/screens/proxy.py", "title"], capture_output=True, text=True).stdout.strip()
    if title:
        passed["CHAT"] = title
before = open(results).read() if os.path.exists(results) else ""
command = ["xcodebuild", "-project", "apps/ios/Zuse.xcodeproj", "-scheme", "Zuse", "-derivedDataPath", "apps/ios/DerivedData",
           "-destination", "id=" + os.environ["PHONE"], "-only-testing:ZuseUITests/PhoneWalk/" + part, "CODE_SIGNING_ALLOWED=YES",
           "-resultBundlePath", os.path.join(os.environ["RUNNER_TEMP"], part + ".xcresult"), "test-without-building"]
end = time.time() + float(os.environ.get("PART_SECONDS", "900"))
with open(os.path.join(os.path.dirname(folder), part + ".log"), "w") as log:
    run = subprocess.Popen(command, stdout=log, stderr=log, env={**os.environ, **{"TEST_RUNNER_" + k: v for k, v in passed.items()}})
    told = False
    while run.poll() is None and time.time() < end:
        if not told and os.path.exists(os.path.join(folder, "take-away")):
            told = True
            time.sleep(20)
            call = urllib.request.Request(f"https://localhost:{port}/standin", b'{"gone": true}', method="POST")
            urllib.request.urlopen(call, context=ssl._create_unverified_context()).read()
        time.sleep(1)
    late = run.poll() is None
    if late:
        run.kill()
        run.wait()
after = open(results).read() if os.path.exists(results) else ""
print(after[len(before):], end="")
print(part, "ran out of time" if late else "ended with " + str(run.returncode))
sys.exit(1 if late or run.returncode or "NO" in after[len(before):] else 0)

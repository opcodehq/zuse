#!/usr/bin/env python3
"""Private stdin/stdout authority protocol. Never run with stdout connected to a log."""
import base64
from datetime import datetime
import json
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


class AuthFailure(Exception):
    pass


def emit(value):
    print(json.dumps(value, separators=(",", ":")), flush=True)


def verification_url(agent, value):
    from urllib.parse import urlsplit
    try:
        url = urlsplit(value)
        port = url.port
    except ValueError:
        raise AuthFailure("invalid_verification_url") from None
    hosts = {"codex": {"auth.openai.com", "chatgpt.com"},
             "grok": {"auth.x.ai", "accounts.x.ai", "grok.com"}}
    if url.scheme != "https" or url.hostname not in hosts.get(agent, set()) or url.username or url.password or url.fragment or port not in (None, 443):
        raise AuthFailure("invalid_verification_url")
    return value


def parse_device_output(agent, text):
    text = re.sub(r"\x1b\][^\x07]*(?:\x07|\x1b\\)", "", text)
    text = re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text).replace("\r", "")
    urls = re.findall(r"https://[^\s<>\"']+", text)
    codes = re.findall(r"(?:one-time|device|verification|user)\s+code(?:\s*\([^\n)]*\))?(?:\s*[:=]\s*|\s*\n\s*)([A-Z0-9][A-Z0-9-]{3,31})\b", text, re.I)
    if not codes:
        codes = re.findall(r"(?:^|\n)\s*(?:CODE\s*:\s*)?((?=[A-Z0-9-]{4,32}\s*(?:\n|$))(?=[A-Z0-9-]*[0-9-])[A-Z0-9][A-Z0-9-]{3,31})\s*(?=\n|$)", text, re.M)
    if not urls or not codes:
        return None
    for url in urls:
        try:
            verified = verification_url(agent, url.rstrip(".,);"))
            return {"event": "device-code", "verificationUrl": verified, "verificationCode": codes[0].upper()}
        except AuthFailure:
            continue
    raise AuthFailure("invalid_verification_url")


def isolated_environment(home):
    # Inherited model, cloud, Git and proxy credentials must never verify another key.
    env = {"PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"), "LANG": "C.UTF-8", "HOME": str(home),
           "CODEX_HOME": str(home / ".codex"), "GROK_HOME": str(home / ".grok"),
           "CLAUDE_CONFIG_DIR": str(home / ".claude"), "XDG_CONFIG_HOME": str(home / ".config"),
           "GEMINI_HOME": str(home / ".gemini"), "AGY_CLI_DISABLE_AUTO_UPDATE": "1",
           "DISABLE_AUTOUPDATER": "1", "NO_COLOR": "1", "BROWSER": "/bin/false"}
    if "TMPDIR" in os.environ:
        # The server's private per-login folder, deleted when the login ends.
        env["TMPDIR"] = os.environ["TMPDIR"]
    return env


def binary(agent):
    return os.environ.get("ZUSE_AUTH_" + agent.upper() + "_BINARY", "agy" if agent == "antigravity" else agent)


# Antigravity: `agy acp --login` prints Google's consent URL, then reads the
# code Google's callback page shows. The server relays both; the token file
# agy writes is stored as-is and only ever opened on the user's own machine.
GOOGLE_PROMPT = re.compile(r"paste\s+the\s+authorization\s+code", re.I)
ANTIGRAVITY_APP_DATA = "antigravity-cli"
ANTIGRAVITY_TOKEN_LIMIT = 16 * 1024
TOKEN_PATH = re.compile(r"^antigravity-cli(?:/[A-Za-z0-9._-]+)+$")


def clean_terminal(text):
    text = re.sub(r"\x1b\][^\x07]*(?:\x07|\x1b\\)", "", text)
    return re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text).replace("\r", "")


def google_url(text):
    from urllib.parse import urlsplit
    for url in re.findall(r"https://[^\s<>\"']+", clean_terminal(text)):
        url = url.rstrip(".,);")
        try:
            parsed = urlsplit(url)
            port = parsed.port
        except ValueError:
            continue
        if (parsed.scheme == "https" and parsed.hostname == "accounts.google.com"
                and parsed.path in ("/o/oauth2/auth", "/o/oauth2/v2/auth") and not parsed.username
                and not parsed.password and not parsed.fragment and port in (None, 443) and len(url) <= 4096):
            return url
    return None


def valid_token_path(relative):
    return len(relative) <= 200 and TOKEN_PATH.match(relative) is not None and not any(
        part in (".", "..") for part in relative.split("/"))


def refresh_token(value):
    token = value.get("token", value) if isinstance(value, dict) else None
    if not isinstance(token, dict):
        return None
    refresh = token.get("refresh_token") or token.get("refreshToken")
    return refresh if isinstance(refresh, str) and refresh else None


def token_candidates(gemini, configured):
    # The configured path first; otherwise any token file agy wrote inside its
    # own app data folder. Never follow links or read large files.
    first = gemini / configured
    yield first
    root = gemini / ANTIGRAVITY_APP_DATA
    if root.is_symlink() or not root.is_dir():
        return
    seen = 0
    for directory, folders, files in os.walk(root, followlinks=False):
        if Path(directory).relative_to(root).parts.__len__() >= 3:
            folders[:] = []
        for name in files:
            seen += 1
            if seen > 256:
                return
            path = Path(directory) / name
            if path != first:
                yield path


def read_antigravity_token(gemini, configured):
    found = []
    for path in token_candidates(gemini, configured):
        if path.is_symlink() or not path.is_file() or path.stat().st_size > ANTIGRAVITY_TOKEN_LIMIT:
            continue
        try:
            text = path.read_text()
            value = json.loads(text)
        except (OSError, UnicodeDecodeError, ValueError):
            continue
        if refresh_token(value):
            found.append((path.relative_to(gemini).as_posix(), text, value))
            if path == gemini / configured:
                break
    if not found:
        raise AuthFailure("auth_credentials_missing")
    relative, text, value = found[0]
    if len(found) > 1 and relative != configured:
        raise AuthFailure("auth_account_ambiguous")
    if not valid_token_path(relative) or not text:
        raise AuthFailure("auth_credentials_invalid")
    # The account is read from the id_token agy already holds; nothing here
    # calls Google or any model with the token.
    token = value.get("token", value)
    claims = {}
    id_token = token.get("id_token") if isinstance(token, dict) else None
    if isinstance(id_token, str) and id_token.count(".") == 2:
        try:
            claims = json.loads(base64.urlsafe_b64decode(id_token.split(".")[1] + "==="))
        except (ValueError, TypeError):
            claims = {}
    email = claims.get("email") if isinstance(claims.get("email"), str) else None
    subject = claims.get("sub") if isinstance(claims.get("sub"), str) else None
    identity = subject or email
    return {"formatVersion": 1, "agent": "antigravity", "method": "google-sign-in",
            "tokenFile": {"tokenPath": relative, "contents": text},
            "providerAccountId": identity if identity and len(identity) <= 256 else None,
            "accountLabel": email if email and len(email) <= 300 else None, "expiresAt": None}


def next_code(line):
    try:
        message = json.loads(line)
    except ValueError:
        raise AuthFailure("auth_code_invalid") from None
    code = message.get("code") if isinstance(message, dict) and message.get("event") == "authorization-code" else None
    if not isinstance(code, str):
        raise AuthFailure("auth_code_invalid")
    code = code.strip()
    if not code or len(code) > 4096 or any(ord(c) < 33 or ord(c) > 126 for c in code):
        raise AuthFailure("auth_code_invalid")
    return code


def google_login(home, env, timeout, configured, codes=None):
    import fcntl
    import pty
    import struct
    import termios
    if not valid_token_path(configured):
        raise AuthFailure("auth_method_unsupported")
    gemini = home / ".gemini"
    if env.get("GEMINI_HOME") != str(gemini) or gemini.is_symlink():
        raise AuthFailure("auth_profile_unavailable")
    gemini.mkdir(mode=0o700, exist_ok=True)
    gemini.chmod(0o700)
    codes = codes if codes is not None else sys.stdin
    env = dict(env, TERM="dumb")
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 4096, 0, 0))
    except OSError:
        pass

    def controlling_terminal():
        try:
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        except OSError:
            pass
    try:
        child = subprocess.Popen([binary("antigravity"), "acp", "--login"], cwd=home, env=env, stdin=slave,
                                 stdout=slave, stderr=slave, start_new_session=True, close_fds=True,
                                 preexec_fn=controlling_terminal)
    except FileNotFoundError:
        os.close(master)
        os.close(slave)
        raise AuthFailure("auth_tool_unavailable") from None
    os.close(slave)
    selector = selectors.DefaultSelector()
    try:
        selector.register(master, selectors.EVENT_READ, "terminal")
        selector.register(codes, selectors.EVENT_READ, "codes")
        output, after_code, shown, sent = "", "", False, False
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for key, _ in selector.select(timeout=0.25):
                if key.data == "terminal":
                    try:
                        chunk = os.read(master, 4096)
                    except OSError:
                        chunk = b""
                    if not chunk:
                        selector.unregister(master)
                        continue
                    text = chunk.decode(errors="replace")
                    if sent:
                        after_code = (after_code + text)[-8192:]
                        if GOOGLE_PROMPT.search(clean_terminal(after_code)):
                            # agy asked again: Google refused the code.
                            raise AuthFailure("auth_code_rejected")
                    else:
                        output = (output + text)[-16384:]
                        url = google_url(output)
                        if url and not shown and GOOGLE_PROMPT.search(clean_terminal(output)):
                            emit({"event": "authorization-url", "verificationUrl": url})
                            shown = True
                else:
                    line = codes.readline(8192)
                    if not line:
                        selector.unregister(codes)
                        continue
                    code = next_code(line)
                    if not shown or sent:
                        raise AuthFailure("auth_code_unexpected")
                    os.write(master, code.encode() + b"\r")
                    sent = True
            if child.poll() is not None:
                if child.returncode != 0 or not sent:
                    raise AuthFailure("auth_login_failed")
                return read_antigravity_token(gemini, configured)
        raise AuthFailure("auth_login_expired")
    finally:
        if child.poll() is None:
            try:
                os.killpg(child.pid, signal.SIGTERM)
            except OSError:
                child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except OSError:
                    child.kill()
                child.wait()
        selector.close()
        os.close(master)


def run(command, home, env, timeout=30, input_text=None, statuses=(0,)):
    try:
        result = subprocess.run(command, cwd=home, env=env, input=input_text, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, text=True, timeout=timeout, check=False)
    except FileNotFoundError:
        raise AuthFailure("auth_tool_unavailable") from None
    except subprocess.TimeoutExpired:
        raise AuthFailure("auth_verification_timeout") from None
    if result.returncode not in statuses or len(result.stdout) > 1024 * 1024:
        raise AuthFailure("auth_verification_failed")
    return result.stdout


def token_email(token):
    if not isinstance(token, str) or token.count(".") != 2:
        return None
    try:
        claims = json.loads(base64.urlsafe_b64decode(token.split(".")[1] + "==="))
    except (TypeError, ValueError):
        return None
    email = claims.get("email") if isinstance(claims, dict) else None
    return email if isinstance(email, str) and 0 < len(email) <= 300 else None


def read_auth(home, agent):
    filename = home / (".codex/auth.json" if agent == "codex" else ".grok/auth.json")
    if filename.is_symlink() or not filename.is_file() or filename.stat().st_size > 131072:
        raise AuthFailure("auth_credentials_missing")
    value = json.loads(filename.read_text())
    if agent == "codex":
        tokens = value.get("tokens", {})
        access, refresh, identity = tokens.get("access_token"), tokens.get("refresh_token"), tokens.get("account_id")
        try:
            claims = json.loads(base64.urlsafe_b64decode(access.split(".")[1] + "==="))
            expiry = int(claims["exp"]) * 1000
        except (KeyError, TypeError, ValueError, IndexError):
            raise AuthFailure("invalid_auth_expiry") from None
        # The access token carries no email; the id_token beside it does.
        label = claims.get("email") or token_email(tokens.get("id_token"))
    else:
        entries = [(key, item) for key, item in value.items() if key.startswith("https://auth.x.ai::") and isinstance(item, dict)]
        if len(entries) != 1:
            raise AuthFailure("auth_account_ambiguous")
        _, tokens = entries[0]
        access, refresh = tokens.get("key"), tokens.get("refresh_token")
        identity = tokens.get("user_id") or tokens.get("email")
        try:
            expiry = int(datetime.fromisoformat(tokens["expires_at"].replace("Z", "+00:00")).timestamp() * 1000)
        except (KeyError, TypeError, ValueError):
            raise AuthFailure("invalid_auth_expiry") from None
        label = tokens.get("email")
    if not all(isinstance(s, str) and 0 < len(s) <= 32768 for s in (access, refresh, identity)) or expiry <= time.time() * 1000 + 60000:
        raise AuthFailure("auth_credentials_invalid")
    return {"formatVersion": 1, "agent": agent, "method": "device-code", "accessToken": access,
            "refreshToken": refresh, "providerAccountId": identity, "accountLabel": label,
            "expiresAt": expiry, "nativeAuth": value}


def device_login(agent, home, env, timeout):
    # Codex requires an explicitly configured CODEX_HOME to exist before it
    # loads any command, including device login. Never borrow a user's profile.
    for name, leaf in (("CODEX_HOME", ".codex"), ("GROK_HOME", ".grok"),
                       ("CLAUDE_CONFIG_DIR", ".claude"), ("XDG_CONFIG_HOME", ".config")):
        profile = home / leaf
        if env.get(name) != str(profile) or profile.is_symlink():
            raise AuthFailure("auth_profile_unavailable")
        try:
            profile.mkdir(mode=0o700, exist_ok=True)
            if not profile.is_dir():
                raise AuthFailure("auth_profile_unavailable")
            profile.chmod(0o700)
        except OSError:
            raise AuthFailure("auth_profile_unavailable") from None
    selector = None
    try:
        command = [binary(agent)] + (["--no-auto-update"] if agent == "grok" else [])
        child = subprocess.Popen(command + ["login", "--device-auth"], cwd=home, env=env,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    except FileNotFoundError:
        raise AuthFailure("auth_tool_unavailable") from None
    try:
        selector = selectors.DefaultSelector()
        selector.register(child.stdout, selectors.EVENT_READ)
        output, previous = "", None
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            for key, _ in selector.select(timeout=0.25):
                chunk = os.read(key.fileobj.fileno(), 4096)
                if chunk:
                    output = (output + chunk.decode(errors="replace"))[-8192:]
                    event = parse_device_output(agent, output)
                    if event and event != previous:
                        emit(event)
                        previous = event
                else:
                    selector.unregister(key.fileobj)
            if child.poll() is not None:
                if child.returncode != 0:
                    raise AuthFailure("auth_login_failed")
                return read_auth(home, agent)
        raise AuthFailure("auth_login_expired")
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
        if selector is not None:
            selector.close()
        child.stdout.close()


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise AuthFailure("auth_verification_redirect")


def check_refusal(status):
    """Returns for a login that is known but over its limit: it is the right one
    and works again when the limit resets. Every other refusal fails, by reason."""
    if status == 429:
        return
    raise AuthFailure("auth_token_rejected" if status in (401, 403) else "auth_verification_failed")


def verify_key(agent, method, secret, home, env):
    if agent == "claude" and method == "setup-token":
        secret = re.sub(r"\s", "", secret)
        env["CLAUDE_CODE_OAUTH_TOKEN"] = secret
        # A refused request ends with status 1 and still says why in its result.
        raw = run([binary(agent), "-p", "Reply only OK.", "--max-turns", "1", "--tools", "", "--output-format", "json",
                   "--strict-mcp-config", "--mcp-config", '{"mcpServers":{}}', "--setting-sources", ""], home, env, statuses=(0, 1))
        try:
            result = json.loads(raw)
        except ValueError:
            raise AuthFailure("auth_verification_failed") from None
        if result.get("is_error") is not False:
            check_refusal(result.get("api_error_status"))
        elif result.get("type") != "result" or result.get("subtype") != "success" or not result.get("result", "").strip():
            raise AuthFailure("auth_verification_failed")
    elif method == "api-key":
        endpoint = {"claude": "https://api.anthropic.com/v1/models", "codex": "https://api.openai.com/v1/models", "grok": "https://api.x.ai/v1/models"}[agent]
        headers = {"Accept": "application/json", "User-Agent": "zuse-credential-authority/1"}
        if agent == "claude":
            headers.update({"x-api-key": secret, "anthropic-version": "2023-06-01"})
        else:
            headers["Authorization"] = "Bearer " + secret
        try:
            with urllib.request.build_opener(NoRedirect).open(urllib.request.Request(endpoint, headers=headers), timeout=20) as response:
                if response.status != 200:
                    raise AuthFailure("auth_verification_failed")
        except urllib.error.HTTPError as error:
            check_refusal(error.code)
        except Exception:
            raise AuthFailure("auth_verification_failed") from None
    else:
        raise AuthFailure("auth_method_unsupported")
    return {"formatVersion": 1, "agent": agent, "method": method, "secret": secret, "expiresAt": None, "accountLabel": None, "providerAccountId": None}


def refresh_native(agent, credential, home, env):
    filename = home / (".codex/auth.json" if agent == "codex" else ".grok/auth.json")
    filename.parent.mkdir(mode=0o700)
    filename.write_text(json.dumps(credential["nativeAuth"]))
    filename.chmod(0o600)
    command = [binary(agent), "app-server", "--listen", "stdio://"] if agent == "codex" else [binary(agent), "--no-auto-update", "--trust", "agent", "--no-leader", "stdio"]
    env["GROK_AUTH_EARLY_INVALIDATION_SECS"] = "315360000"
    child = subprocess.Popen(command, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    try:
        request = {"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "zuse-cloud-auth", "version": "1"}}} if agent == "codex" else {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}}
        child.stdin.write(json.dumps(request) + "\n");child.stdin.flush()
        for _ in range(64):
            line = child.stdout.readline(131073)
            if not line or len(line) > 131072:
                raise AuthFailure("auth_refresh_failed")
            response = json.loads(line)
            if response.get("id") == 1:
                if "error" in response:
                    raise AuthFailure("auth_refresh_failed")
                if agent == "codex":
                    child.stdin.write(json.dumps({"method": "initialized"}) + "\n")
                    request = {"id": 2, "method": "account/read", "params": {"refreshToken": True}}
                else:
                    ids = [v.get("id") for v in response.get("result", {}).get("authMethods", [])]
                    method = "cached_token" if "cached_token" in ids else "grok.com" if "grok.com" in ids else None
                    if method is None:
                        raise AuthFailure("auth_refresh_failed")
                    request = {"jsonrpc": "2.0", "id": 2, "method": "authenticate", "params": {"methodId": method, "_meta": {"headless": True}}}
                child.stdin.write(json.dumps(request) + "\n");child.stdin.flush()
            elif response.get("id") == 2:
                if "error" in response:
                    raise AuthFailure("auth_refresh_failed")
                return read_auth(home, agent)
        raise AuthFailure("auth_refresh_failed")
    except (AuthFailure, ValueError):
        # The CLI may have persisted a rotation before a later account/read
        # failure. Preserve it rather than retrying the consumed refresh token.
        rotated = read_auth(home, agent)
        if rotated["refreshToken"] != credential.get("refreshToken"):
            return rotated
        raise
    finally:
        if child.poll() is None:
            child.terminate()
            try: child.wait(timeout=2)
            except subprocess.TimeoutExpired: child.kill();child.wait()
        child.stdin.close()
        child.stdout.close()


def main():
    signal.signal(signal.SIGTERM, lambda *_: (_ for _ in ()).throw(AuthFailure("auth_cancelled")))
    # One request line. A Google sign-in keeps stdin open for the pasted code.
    raw = sys.stdin.readline(262145)
    if len(raw) > 262144:
        raise AuthFailure("invalid_auth_request")
    request = json.loads(raw)
    agent, method = request["agent"], request["method"]
    google = agent == "antigravity" and method == "google-sign-in"
    if not google and (agent not in ("claude", "codex", "grok") or method not in ("api-key", "setup-token", "device-code") or (method == "setup-token" and agent != "claude") or (method == "device-code" and agent == "claude")):
        raise AuthFailure("auth_method_unsupported")
    if google and request.get("action") is not None:
        # agy refreshes its own token on the user's machine.
        raise AuthFailure("auth_method_unsupported")
    timeout = min(max(int(request.get("timeoutSeconds", 60)), 1), 900)
    signal.signal(signal.SIGALRM, lambda *_: (_ for _ in ()).throw(AuthFailure("auth_operation_timeout")))
    signal.alarm(timeout)
    with tempfile.TemporaryDirectory(prefix="zuse-authority-") as directory:
        home = Path(directory)
        home.chmod(0o700)
        env = isolated_environment(home)
        if google:
            result = google_login(home, env, timeout, request.get("tokenPath", ""))
        elif request.get("action") == "refresh":
            result = refresh_native(agent, request["credential"], home, env)
        elif method == "device-code":
            result = device_login(agent, home, env, timeout)
        else:
            result = verify_key(agent, method, request["secret"], home, env)
    emit({"event": "verified", "credential": result})


if __name__ == "__main__":
    try:
        main()
    except AuthFailure as error:
        emit({"event": "error", "code": str(error)})
        sys.exit(1)
    except Exception:
        emit({"event": "error", "code": "auth_operation_failed"})
        sys.exit(1)

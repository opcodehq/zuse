"""Stands between the phone and staging: the phone only ever has a made-up token, which is swapped here
for the real one. Changes are let through only for what this run created itself, so nothing else in the
account can be touched. Prints nothing about the account."""
import http.client, json, os, re, select, socket, ssl, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# Read from the release gate's script, so it is written nowhere else.
HOST = re.search(r"^staging=https://(\S+)$", open("scripts/desktop-release-gate.sh").read(), re.M)[1]
TOKEN, MADE, LOG = (os.path.join(os.environ["PRIVATE"], n) for n in ("token", "made", "requests.log"))
CREATE = "/v1/cloud/workspaces"
DROP = {"host", "authorization", "connection", "transfer-encoding", "content-length", "accept-encoding"}


def made():
    return open(MADE).read().split() if os.path.exists(MADE) else []


def allowed(method, path):
    if method == "GET" or path == CREATE or path.startswith("/v1/cloud/launch-assets/"):
        return True
    own = re.match(r"/v1/cloud/workspaces/([^/]+)(/|$)", path)
    return bool(own and own[1] in made())


def ask(method, path, body=None, headers=()):
    link = http.client.HTTPSConnection(HOST, timeout=60, context=ssl.create_default_context())
    link.request(method, path, body, {**dict(headers), "Authorization": "Bearer " + open(TOKEN).read().strip()})
    answer = link.getresponse()
    return answer.status, answer.getheaders(), answer.read()


def relay(near, far):
    """One thread for both ways: a TLS connection must not be read and written at the same time."""
    other = {near: far, far: near}
    for end in other:
        end.settimeout(0)
    try:
        while True:
            ready = [end for end in other if end.pending()] or select.select(list(other), [], [], 300)[0]
            if not ready:
                return
            for end in ready:
                try:
                    data = end.recv(65536)
                except (ssl.SSLWantReadError, ssl.SSLWantWriteError):
                    continue
                if not data:
                    return
                other[end].settimeout(30)
                other[end].sendall(data)
                other[end].settimeout(0)
    except OSError:
        pass
    finally:
        far.close()


class Between(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def tunnel(self, path):
        """The chat's own connection: its ticket is checked by staging, here only whose chat it is."""
        if not allowed("POST", path):
            return self.send_error(403)
        far = ssl.create_default_context().wrap_socket(socket.create_connection((HOST, 443), 30), server_hostname=HOST)
        lines = [f"GET {self.path} HTTP/1.1", f"Host: {HOST}"]
        lines += [f"{k}: {v}" for k, v in self.headers.items() if k.lower() not in ("host", "authorization", "origin")]
        far.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        relay(self.connection, far)
        self.close_connection = True

    def handle_any(self):
        if self.headers.get("upgrade", "").lower() == "websocket":
            return self.tunnel(self.path.split("?")[0])
        body = self.rfile.read(int(self.headers.get("content-length") or 0)) or None
        path = self.path.split("?")[0]
        began = time.time()
        try:
            if not allowed(self.command, path):
                status, headers, reply = 403, [], b'{"error":"not_this_runs_own"}'
            else:
                status, headers, reply = ask(self.command, self.path, body, [(k, v) for k, v in self.headers.items() if k.lower() not in DROP])
                if status == 401:
                    # The run's token ran out: not something the app should take for its own sign-in.
                    status, headers, reply = 503, [], b"{}"
                    path += " token-ended"
                if path.endswith("/gateway/ticket") and status < 300:
                    # The app takes a ticket only for the address it asked.
                    reply = reply.replace(f"wss://{HOST}/".encode(), f"wss://{self.headers['host']}/".encode())
                if self.command == "POST" and path == CREATE and status < 300:
                    value = json.loads(reply)
                    with open(MADE, "a") as out:
                        out.write((value.get("workspace") or value)["workspaceId"] + "\n")
        except Exception as error:
            status, headers, reply = 502, [], b"{}"
            path += " " + type(error).__name__
        with open(LOG, "a") as out:
            out.write(f"{time.strftime('%H:%M:%S')} {self.command} {path} {status} {time.time() - began:.1f}s {len(reply)}\n")
        self.send_response(status)
        for key, value in headers:
            if key.lower() not in ("transfer-encoding", "connection", "content-length"):
                self.send_header(key, value)
        self.send_header("content-length", str(len(reply)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(reply)

    do_GET = do_POST = do_PATCH = do_DELETE = do_PUT = handle_any


def clean_up():
    """Deletes the chats this run made, with their computers, and no others."""
    left = 0
    for id in made():
        for attempt in range(6):
            status, _, _ = ask("POST", f"{CREATE}/{id}/delete", json.dumps({"workspaceId": id, "commandId": "zz-phone-" + id}), {"content-type": "application/json"}.items())
            if status < 300 or status == 404:
                break
            time.sleep(5)
        else:
            left += 1
            print("not deleted, last answer", status)
    status, _, reply = ask("GET", CREATE)
    if status == 200:
        others = [w for w in json.loads(reply)["workspaces"] if "zz phone" in str(w.get("title")).lower() and w["workspaceId"] not in made()]
        print("chats named zz phone that this run did not make itself:", len(others))
    print("made", len(made()), "deleted", len(made()) - left)
    sys.exit(1 if left else 0)


if __name__ == "__main__":
    if sys.argv[1] == "clean-up":
        clean_up()
    if sys.argv[1] == "title":
        # Only into the part's own environment.
        for id in made()[:1]:
            row = json.loads(ask("GET", f"{CREATE}/{id}")[2])
            print((row.get("workspace") or row).get("title") or "")
        sys.exit()
    os.umask(0o077)
    server = ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Between)
    secure = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    secure.load_cert_chain(sys.argv[2], sys.argv[3])
    server.socket = secure.wrap_socket(server.socket, server_side=True)
    server.serve_forever()

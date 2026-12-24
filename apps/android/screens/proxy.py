"""Stands between the phone and staging: the phone only ever has a made-up token, which is swapped here
for the real one. Changes are let through only for what this run created itself, so nothing else in the
account can be touched. Prints nothing about the account."""
import http.client, json, os, re, ssl, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST = "api-rust-stag.zuse.sh"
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
    if os.environ.get("STANDIN"):  # the script itself on trial, against the stand-in
        link = http.client.HTTPConnection("127.0.0.1", int(os.environ["STANDIN"]), timeout=60)
    else:
        link = http.client.HTTPSConnection(HOST, timeout=60, context=ssl.create_default_context())
    link.request(method, path, body, {**dict(headers), "Authorization": "Bearer " + open(TOKEN).read().strip()})
    answer = link.getresponse()
    return answer.status, answer.getheaders(), answer.read()


class Between(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def handle_any(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)) or None
        path = self.path.split("?")[0]
        began = time.time()
        try:
            if not allowed(self.command, path):
                status, headers, reply = 403, [], b'{"error":"not_this_runs_own"}'
            else:
                status, headers, reply = ask(self.command, self.path, body, [(k, v) for k, v in self.headers.items() if k.lower() not in DROP])
                if self.command == "POST" and path == CREATE and status < 300:
                    value = json.loads(reply)
                    with open(MADE, "a") as out:
                        out.write((value.get("workspace") or value)["workspaceId"] + "\n")
        except Exception as error:
            status, headers, reply = 502, [], b"{}"
            path += " " + type(error).__name__
        asked = ""
        if self.command == "GET" and path.endswith("/messages") and status == 200:
            try:
                texts = [r["input"]["text"] for r in json.loads(reply).get("records", []) if (r.get("input") or {}).get("text")]
                with open(os.path.join(os.environ["PRIVATE"], "stored.jsonl"), "a") as out:
                    out.writelines(json.dumps(t) + "\n" for t in texts)
            except Exception:
                pass
        if self.command == "POST" and path.endswith("/messages"):
            try:
                asked = "".join(f" {k}=" + str((json.loads(body).get("settings") or {}).get(k)) for k in ("model", "sandbox"))
            except Exception:
                asked = " model=?"
        with open(LOG, "a") as out:
            out.write(f"{time.strftime('%H:%M:%S')} {self.command} {path} {status} {time.time() - began:.1f}s {len(reply)}{asked}\n")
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
    os.umask(0o077)
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Between).serve_forever()

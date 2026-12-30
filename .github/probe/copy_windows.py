"""On a real Windows desktop: open a Word document and a book in the built app, select text with the mouse, press Ctrl+C."""
import json, os, pathlib, subprocess, sys, time, zipfile
from PIL import ImageGrab
from pywinauto import Desktop, keyboard, mouse
import win32clipboard
pictures = pathlib.Path("pictures"); pictures.mkdir(exist_ok=True)
files = {f.name: f.resolve() for f in pathlib.Path("app").rglob("*.exe")}
temp = pathlib.Path(os.environ["RUNNER_TEMP"]); project = temp / "reports"; data = temp / "zuse-data"
project.mkdir(); data.mkdir()
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'; R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"; P = "http://schemas.openxmlformats.org/package/2006"
body = "".join(f"<w:p><w:r><w:t>{t}</w:t></w:r></w:p>" for t in ["The outer harbour was measured between March and October.", "The north pier was repaired in June, so larger ships can moor there again.", "The next measurements are planned for spring 2028."])
with zipfile.ZipFile(project / "Harbour survey.docx", "w") as z:
    z.writestr("[Content_Types].xml", f'<?xml version="1.0"?><Types xmlns="{P}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>')
    z.writestr("_rels/.rels", f'<?xml version="1.0"?><Relationships xmlns="{P}/relationships"><Relationship Id="r1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>')
    z.writestr("word/document.xml", f'<?xml version="1.0"?><w:document {W}><w:body>{body}</w:body></w:document>')
def page(t, *ps): return f'<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>{t}</title></head><body><h1>{t}</h1>{"".join(f"<p>{x}</p>" for x in ps)}</body></html>'
with zipfile.ZipFile(project / "The lighthouse.epub", "w") as z:
    z.writestr("mimetype", "application/epub+zip")
    z.writestr("META-INF/container.xml", '<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>')
    z.writestr("book.opf", '<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>')
    z.writestr("a.xhtml", page("The keeper", "Every evening at six the keeper climbed the ninety steps and lit the lamp.")); z.writestr("b.xhtml", page("The storm", "The storm came in from the west on the third of November."))
(data / "ui-settings.json").write_text(json.dumps({"workspaceOnboardingCompleted": True, "tourCompleted": True, "setupChecklists": {"local": True}}))
off = "http://127.0.0.1:9"
stand_in = temp / "bin"; stand_in.mkdir(); (stand_in / "claude.cmd").write_text("@echo 2.1.358 (Claude Code)\r\n")
env = {**os.environ, "PATH": f"{stand_in};{os.environ['PATH']}", "ZUSE_DATA_DIR": str(data), "ZUSE_IPC_PORT": "27991", "ZUSE_API_URL": off, "ZUSE_CLOUD_API_URL": off, "ZUSE_EDGE_URL": off, "ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP": "1", "ZUSE_ANALYTICS_ENABLED": "0", "ZUSE_AUTO_UPDATE": "0"}
app = subprocess.Popen([files["zuse.exe"], "app"], env=env, stdout=open(pictures / "app.log", "w"), stderr=subprocess.STDOUT)
step = 0
def shot(name):
    global step; step += 1; ImageGrab.grab().save(pictures / f"{step:02}-{name}.png"); print(f"{step:02} {name}: app {'runs' if app.poll() is None else 'ended'}", flush=True)
def names():
    win = max(Desktop(backend="uia").windows(process=app.pid), key=lambda w: w.rectangle().width() * w.rectangle().height())
    return [(e.window_text(), e.element_info.control_type, e.rectangle()) for e in win.descendants() if e.window_text()]
def dump(name): (pictures / f"{step:02}-{name}.txt").write_text("\n".join(f"{t!r} {k} {r}" for t, k, r in names()), encoding="utf-8")
def click(text, which=0):
    found = [r for t, _, r in names() if t.strip() == text]
    if len(found) <= which: print("not found:", text, flush=True); return False
    r = found[which]; mouse.click(coords=((r.left + r.right) // 2, (r.top + r.bottom) // 2)); time.sleep(2); return True
def clipboard():
    win32clipboard.OpenClipboard()
    try: return win32clipboard.GetClipboardData(win32clipboard.CF_UNICODETEXT) if win32clipboard.IsClipboardFormatAvailable(win32clipboard.CF_UNICODETEXT) else None
    finally: win32clipboard.CloseClipboard()
time.sleep(25); shot("started")
calls = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "probe", "version": "1"}}},
         {"jsonrpc": "2.0", "method": "notifications/initialized"},
         {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "create_chat", "arguments": {"kind": "chat", "title": "Harbour", "harness": "claude-code", "cwd": str(project)}}}]
mcp = subprocess.Popen([files["zuse-cli.exe"], "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8")
import threading, queue
lines = queue.Queue(); threading.Thread(target=lambda: [lines.put(l) for l in mcp.stdout], daemon=True).start()
def answer(wanted, seconds=60):
    until = time.time() + seconds
    while time.time() < until:
        try: line = lines.get(timeout=1)
        except queue.Empty: continue
        if f'"id":{wanted}' in line.replace(" ", ""): return line.strip()
    return "no answer"
for call in calls[:2]: mcp.stdin.write(json.dumps(call) + "\n"); mcp.stdin.flush()
answer(1)
mcp.stdin.write(json.dumps(calls[2]) + "\n"); mcp.stdin.flush(); print("mcp:", answer(2)[:600], flush=True); time.sleep(4)
exec(pathlib.Path(".github/probe/steps.py").read_text())
app.kill()

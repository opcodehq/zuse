
import ctypes
user = ctypes.windll.user32
def clicks(x, y, n):
    user.SetCursorPos(x, y); time.sleep(0.3)
    for _ in range(n): user.mouse_event(2, 0, 0, 0, 0); user.mouse_event(4, 0, 0, 0, 0); time.sleep(0.05)
    time.sleep(0.3)
def empty():
    win32clipboard.OpenClipboard(); win32clipboard.EmptyClipboard(); win32clipboard.CloseClipboard()
def copy(label):
    seen = []
    for y in range(225, 520, 20):
        empty(); clicks(640, y, 3); keyboard.send_keys("^c"); time.sleep(0.4); text = clipboard()
        if text and text not in seen: seen.append(text); print(f"{label}: Ctrl+C at {y} gave {text!r}", flush=True)
        if text and len(seen) == 2: shot(label + " selected")
    if not seen: print(f"{label}: nothing copied", flush=True)
shot("chat created"); dump("chat created")
click("Harbour"); shot("chat open"); dump("chat open")
click("Toggle right sidebar"); shot("right side"); dump("right side")
click("Files"); shot("files"); dump("files")
if click("Harbour survey.docx"): copy("word")
shot("word"); dump("word")
if click("The lighthouse.epub"): copy("book"); keyboard.send_keys("{RIGHT}"); time.sleep(1); shot("book next page")

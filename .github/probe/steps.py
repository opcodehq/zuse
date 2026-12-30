import ctypes
user = ctypes.windll.user32
def clicks(x, y, n):
    user.SetCursorPos(x, y); time.sleep(0.2)
    for _ in range(n): user.mouse_event(2, 0, 0, 0, 0); user.mouse_event(4, 0, 0, 0, 0); time.sleep(0.05)
    time.sleep(0.2)
def empty():
    win32clipboard.OpenClipboard(); win32clipboard.EmptyClipboard(); win32clipboard.CloseClipboard()
def copy(label):
    seen = []
    for x in (1450, 1300, 1600):
        for y in range(180, 620, 22):
            empty(); clicks(x, y, 3); keyboard.send_keys("^c"); time.sleep(0.3); text = clipboard()
            if text and text not in seen: seen.append(text); print(f"{label}: Ctrl+C at {x},{y} gave {text!r}", flush=True); shot(f"{label} selected {len(seen)}")
            if len(seen) == 2: return
        if seen: return
    print(f"{label}: nothing copied", flush=True)
def find(name):
    keyboard.send_keys("^p"); time.sleep(2); shot("search"); keyboard.send_keys(name, with_spaces=True); time.sleep(2); shot("found " + name)
    keyboard.send_keys("{ENTER}"); time.sleep(4); shot("open " + name); dump("open " + name)
win = max(Desktop(backend="uia").windows(process=app.pid), key=lambda w: w.rectangle().width() * w.rectangle().height())
user.ShowWindow(win.handle, 3); time.sleep(2); shot("maximised")
clicks(140, 180, 1); clicks(140, 355, 1); time.sleep(1); shot("chat")
find("Harbour"); copy("word")
find("lighthouse"); copy("book")
keyboard.send_keys("{RIGHT}"); time.sleep(1); shot("book next page")

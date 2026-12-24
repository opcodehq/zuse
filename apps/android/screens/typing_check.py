"""Which one loses the end of a long message: the app, the keyboard, or the tool that types? The same words
typed several ways, into this app and into another app's field, and read back each time."""
import os, sys, time
import xml.etree.ElementTree as ET
from phone import Phone, seed, b64, shell, adb
from standin import CHATS, HISTORY

p = Phone()
seed({"account": {"access_token": f"e30.{b64({'sub': 'user_test', 'email': 'ada@zuse.invalid', 'exp': 4102444800})}.test",
                  "refresh_token": "test", "user": {"first_name": "Sam"}}, "chats": {f"w-{c}|s-{c}": HISTORY for c in CHATS}})
LONG = "Run this in the shell and wait for it: sleep 60; echo done. Then reply with only the word camel spelled backwards."
PLAIN = "please read the whole file and then tell me which of the tests are slow and why they are so slow today"
GBOARD = "com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME"
TIMES = 4
lost = {}


def field():
    """The lowest text field on screen, and what it holds."""
    out = shell("rm -f /sdcard/v.xml; uiautomator dump /sdcard/v.xml >/dev/null 2>&1; cat /sdcard/v.xml")
    if "<?xml" not in out:
        return None, ""
    nodes = [n for n in ET.fromstring(out[out.index("<?xml"):]).iter("node") if n.get("class", "").endswith(("EditText", "AutoCompleteTextView"))]
    return (nodes[-1].get("bounds"), nodes[-1].get("text")) if nodes else (None, "")


def tool(text):
    shell("input text '" + text.replace(" ", "%s") + "'", timeout=120)


def words(text):
    for word in text.split(" "):
        shell("input text '" + word + "%s'")
        time.sleep(0.2)


def fingers(gap):
    """Taps on the keyboard's own keys, as a person does, `gap` ms apart."""
    keys = {" ": (544, 2180)}
    for row, left, y in (("qwertyuiop", 60, 1709), ("asdfghjkl", 112, 1868), ("zxcvbnm", 218, 2022)):
        keys.update({c: (left + 107 * i, y) for i, c in enumerate(row)})

    def go(text):
        script = "type= raw events\ncount= 1\nspeed= 1.0\nstart data >>\n" + "".join(f"Tap({keys[c][0]},{keys[c][1]},30)\nUserWait({gap})\n" for c in text)
        adb("shell", "cat > /data/local/tmp/keys", data=script.encode())
        shell("monkey -f /data/local/tmp/keys 1", timeout=180)
    return go


def app():
    p.close()
    p.open()
    p.wait("Needs credits", 40)
    p.tap("Fix the login redirect")
    time.sleep(3)
    p.tap("<field>", exact=True, last=True)


def newchat():
    p.close()
    p.open()
    p.wait("Needs credits", 40)
    p.tap("New chat", exact=True)
    time.sleep(3)
    p.tap("<field>", exact=True, last=True)


def other():
    shell("am force-stop com.google.android.settings.intelligence; am force-stop com.android.settings")
    shell("am start -W -a android.settings.APP_SEARCH_SETTINGS")
    time.sleep(3)


def clear():
    for _ in range(4):
        shell("input keyevent KEYCODE_MOVE_END; input keyevent " + "KEYCODE_DEL " * 70)
        if not field()[1] or "sk Zuse" in field()[1] or "earch" in field()[1]:
            return


def case(name, where, how, text):
    where()
    for turn in range(TIMES):
        clear()
        time.sleep(1)
        began = time.time()
        how(text)
        took = time.time() - began
        time.sleep(4)
        held = field()[1]
        same = held.strip().lower() == text.strip().lower()
        lost.setdefault(name, []).append(same)
        p.say(f"{name} #{turn + 1}: {'WHOLE' if same else 'LOST'} typed {len(text)} held {len(held.strip())} in {took:.1f}s, ends {held[-24:]!r}")
        if turn == 0 or not same:
            p.shot(name.replace(" ", "-") + f"-{turn + 1}")


case("app, tool", app, tool, LONG)
case("other app, tool", other, tool, LONG)
case("new chat, tool", newchat, tool, LONG)
case("app, word by word", app, words, LONG)
case("app, fingers 90ms", app, fingers(60), PLAIN)
case("other app, fingers 90ms", other, fingers(60), PLAIN)
case("app, fingers 180ms", app, fingers(150), PLAIN)
shell("settings put secure show_ime_with_hard_keyboard 0")
p.say(shell(f"ime disable {GBOARD}").strip())
case("app, tool, no keyboard", app, tool, LONG)
case("other app, tool, no keyboard", other, tool, LONG)
for name, turns in lost.items():
    p.say(f"SUMMARY {name}: whole {sum(turns)} of {len(turns)}")

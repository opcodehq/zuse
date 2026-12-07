// Enter key in the composer: Auto, Send and New line, with a physical and a software keyboard.
// Gboard on Android reports letters as key "Unidentified", code "" and keyCode 229, and Enter as a physical key.
// The test copies that: "gboard" types such letters before the Enter, "external" types real ones.
// Usage: node e2e/enter-key.mjs   (ZUSE_ASSETS reuses a build, ZUSE_SERVER picks the engine binary, ZUSE_CHROME the browser)
import { buildApp, openBrowser, startEngine } from "./harness.mjs";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets });
// Opened inside the try below, so the engine closes even when the browser does not start.
let page;
const E =(expression) => page.eval(expression);
const step = async (name, fn) => {
  process.stdout.write(`- ${name} … `);
  await fn();
  console.log("ok");
};
const expect = (value, what) => {
  if (!value) throw new Error(what);
};
const input = `document.querySelector(".cmp-input")`;

// A key press is sent when the app calls preventDefault on it. Otherwise the browser inserts a newline.
const press = async ({ keyboard, touch = false, shift = false, alt = false, viewport }) => {
  // A send can leave the screen, so reload to a clean composer before each press.
  await reload();
  await E(`(() => { const t = ${input}; t.focus(); t.value = ""; t.dispatchEvent(new Event("input", { bubbles: true })); return true })()`);
  await page.type("hi");
  const key = (init) => E(`(() => { ${input}.dispatchEvent(new KeyboardEvent("keydown", { ...${init}, bubbles: true })); return true })()`);
  // A touch comes first, as on a phone. It also makes the app forget the earlier keys.
  if (touch) await E(`(() => { ${input}.dispatchEvent(new PointerEvent("pointerdown", { pointerType: "touch", bubbles: true })); return true })()`);
  if (keyboard === "gboard") await key(`{ key: "Unidentified", code: "", keyCode: 229 }`);
  if (keyboard === "external" || keyboard === "external-ime") await key(`{ key: "a", code: "KeyA", keyCode: 65 }`);
  // A soft keyboard can send Backspace as a real key event. It must not look like a physical keyboard.
  if (keyboard === "gboard") await key(`{ key: "Backspace", code: "Backspace", keyCode: 8 }`);
  // Gboard also reports keyCode 229 while an external keyboard types, for example when it ends a composition.
  if (keyboard === "external-ime") await key(`{ key: "Unidentified", code: "", keyCode: 229 }`);
  // The window and the visual viewport of a phone, in CSS pixels, with the zoom. A software keyboard takes space on the screen.
  if (viewport) await E(`(() => { const v = ${JSON.stringify(viewport)}; const set = (target, name, value) => Object.defineProperty(target, name, { get: () => value, configurable: true }); set(window, "innerHeight", v.innerHeight); set(visualViewport, "height", v.height); set(visualViewport, "scale", v.scale); return true })()`);
  await E(`(() => { window.__prevented = null; document.addEventListener("keydown", (e) => { if (e.key === "Enter") window.__prevented = e.defaultPrevented; }, { once: true }); return true })()`);
  await page.call("Input.dispatchKeyEvent", { type: "rawKeyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, modifiers: (alt ? 1 : 0) | (shift ? 8 : 0) });
  await page.call("Input.dispatchKeyEvent", { type: "char", key: "Enter", code: "Enter", text: "\r", windowsVirtualKeyCode: 13, modifiers: (alt ? 1 : 0) | (shift ? 8 : 0) });
  await page.call("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  return E(`window.__prevented`);
};
const reload = async () => {
  await page.call("Page.reload", { ignoreCache: true });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && !!${input}`);
  await new Promise((resolve) => setTimeout(resolve, 300));
};
const setMode = async (mode, coarse = false) => {
  await E(`localStorage.setItem("zuse.web.preferences.v1", JSON.stringify({ ...JSON.parse(localStorage.getItem("zuse.web.preferences.v1") ?? "{}"), enterKey: ${JSON.stringify(mode)} }))`);
  // Touch emulation makes the primary pointer coarse, as on a phone.
  await page.call("Emulation.setEmitTouchEventsForMouse", { enabled: coarse, configuration: "mobile" });
  await page.call("Emulation.setTouchEmulationEnabled", { enabled: coarse, maxTouchPoints: 5 });
  await reload();
};
const sends = async (options) => (await press(options)) === true;

try {
  page = await openBrowser(engine.url, { width: 1280, height: 820 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && !!${input}`);

  await step("send mode: Enter sends, Shift+Enter does not", async () => {
    await setMode("send");
    expect(await sends({ keyboard: "external" }), "Enter should send");
    expect(await sends({ keyboard: "gboard", touch: true }), "Enter from a software keyboard should send");
    expect(!(await sends({ keyboard: "external", shift: true })), "Shift+Enter should insert a new line");
  });

  await step("newline mode: Enter never sends, Alt+Enter still sends", async () => {
    await setMode("newline");
    expect(!(await sends({ keyboard: "external" })), "Enter should insert a new line");
    expect(!(await sends({ keyboard: "gboard", touch: true })), "Enter from a software keyboard should insert a new line");
    expect(await sends({ keyboard: "gboard", alt: true }), "Alt+Enter should send");
  });

  await step("auto mode on a desktop: Enter sends", async () => {
    await setMode("auto");
    expect(await sends({ keyboard: "external" }), "Enter should send");
    expect(await sends({ keyboard: "gboard" }), "Enter after an input method (keyCode 229) should send");
    expect(!(await sends({ keyboard: "external", shift: true })), "Shift+Enter should insert a new line");
  });

  await step("auto mode on a phone: software Enter inserts a new line, external keyboard sends", async () => {
    await setMode("auto", true);
    expect(!(await sends({ keyboard: "gboard", touch: true })), "software Enter should insert a new line");
    expect(await sends({ keyboard: "external", touch: true }), "external keyboard Enter should send");
    expect(await sends({ keyboard: "external-ime", touch: true }), "external keyboard Enter after an input method event should send");
    expect(!(await sends({ keyboard: "none", touch: true })), "Enter with nothing typed after a touch should insert a new line");
    expect(await E(`${input}.getAttribute("enterkeyhint")`) === "enter", "Enter key hint should be enter");
  });

  await step("auto mode on a touch laptop: software Enter after a touch inserts a new line", async () => {
    await setMode("auto", false);
    expect(!(await sends({ keyboard: "gboard", touch: true })), "software Enter should insert a new line");
    expect(await sends({ keyboard: "external", touch: true }), "physical Enter should send");
  });

  await step("auto mode on iOS: letters look physical, so only the open keyboard gives a new line", async () => {
    await setMode("auto", true);
    await page.call("Network.setUserAgentOverride", { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 16_7_16 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6.2 Mobile/15E148 Safari/604.1" });
    try {
      const inner = await E(`innerHeight`);
      // The keyboard takes 269 px of the screen. iOS zooms on focus, and then the window size follows the zoom:
      // a real iPhone with a 1.333 zoom reported inner 476 and, with the keyboard open, vv 274, for a full height of 635.
      const open = (scale) => ({ innerHeight: inner / scale, height: (inner - 269) / scale, scale });
      const hidden = (scale) => ({ innerHeight: inner / scale, height: inner / scale, scale });
      expect(!(await sends({ keyboard: "external", touch: true, viewport: open(1) })), "keyboard open should insert a new line");
      expect(!(await sends({ keyboard: "external", touch: true, viewport: open(1.333) })), "keyboard open and zoomed by iOS should insert a new line");
      expect(await sends({ keyboard: "external", touch: true, viewport: hidden(1) }), "keyboard hidden should send");
      expect(await sends({ keyboard: "external", touch: true, viewport: hidden(1.333) }), "keyboard hidden and zoomed by iOS should send");
    } finally {
      await page.call("Network.setUserAgentOverride", { userAgent: "" });
    }
  });

  await step("the Settings > General control stores the choice and the composer follows it", async () => {
    await setMode("auto");
    await page.key(",", "Comma", 188, 2);
    await page.waitFor(`!!document.querySelector("#settings-tab-general")`);
    await page.click("#settings-tab-general");
    await page.waitFor(`!!document.querySelector('[role=radiogroup][aria-label="Enter key"]')`);
    const choice = (label) => E(`(() => { const b = [...document.querySelectorAll('[role=radiogroup][aria-label="Enter key"] button')].find((e) => e.textContent.trim() === ${JSON.stringify(label)}); b.click(); return b.getAttribute("aria-checked") })()`);
    await choice("New line");
    expect(await E(`JSON.parse(localStorage.getItem("zuse.web.preferences.v1")).enterKey`) === "newline", "New line should be stored");
    await choice("Send");
    expect(await E(`JSON.parse(localStorage.getItem("zuse.web.preferences.v1")).enterKey`) === "send", "Send should be stored");
    await reload();
    expect(await sends({ keyboard: "gboard", touch: true }), "Send mode should survive a reload");
  });

  expect(page.errors.length === 0, `Browser errors: ${page.errors.join("\n")}`);
  console.log("enter-key e2e passed");
} finally {
  try {
    await page?.close();
  } finally {
    await engine.close();
  }
}

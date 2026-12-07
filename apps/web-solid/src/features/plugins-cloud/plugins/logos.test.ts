import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createLogoResolver } from "./logos";

const table = readFileSync(new URL("../../../../../../crates/icons/src/plugins.rs", import.meta.url), "utf8");
const logoUrl = createLogoResolver(table, {
  "assets/linear.png": "/linear.png",
  "assets/better-stack.jpg": "/better-stack.jpg",
});

test("does not forward custom server URLs or credentials", () => {
  for (const domain of ["", "localhost", "https://example.com/private", "user:secret@example.com", "example.com?token=secret"]) {
    assert.equal(logoUrl(domain), null);
  }
});

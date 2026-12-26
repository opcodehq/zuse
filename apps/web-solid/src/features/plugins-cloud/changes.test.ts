import assert from "node:assert/strict";
import { test } from "node:test";
import { readFrame } from "./change-frame";

const all = "all" as const;
test("a feed that starts or lost changes has everything read again", () => {
  assert.deepEqual(readFrame({ type: "connected" }, false), { live: true, changed: all });
  assert.deepEqual(readFrame({ type: "reset" }, true), { changed: all });
  // Joining a feed that already works: the page has just read; one that comes back has not.
  assert.deepEqual(readFrame({ type: "revalidate", live: true }, false), { live: true, changed: undefined });
  assert.deepEqual(readFrame({ type: "revalidate", live: true }, true), { live: true, changed: all });
  assert.deepEqual(readFrame({ type: "revalidate", live: false }, true), {});
  assert.deepEqual(readFrame({ type: "reconnecting" }, true), { live: false });
});

test("events name what to read, and a chat no longer shared changes the list", () => {
  const read = readFrame({ type: "events", events: [{ kind: "billing" }, {}], revokedWorkspaceIds: ["w"] }, true);
  assert.equal(read.live, true);
  assert.deepEqual([...(read.changed as ReadonlySet<string>)].sort(), ["billing", "workspace"]);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { cloudChatLink } from "./cloud-chat-link";

test("an Open in Zuse link names its cloud chat and leaves the address", () => {
  assert.deepEqual(cloudChatLink("https://code.zuse.sh/app/?cloud-chat=ws_1-a&keep=1#x"), { workspaceId: "ws_1-a", address: "/app/?keep=1#x" });
  assert.deepEqual(cloudChatLink("https://code.zuse.sh/app/?cloud-chat=../a"), { workspaceId: null, address: "/app/" });
  assert.equal(cloudChatLink("https://code.zuse.sh/app/"), null);
});

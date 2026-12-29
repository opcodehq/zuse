import assert from "node:assert/strict";
import { test } from "node:test";
import { isKeyLink, keyNames, replaceKeys, type KeyPlace } from "./pastedKeyLinks";

const FILE = "0f9d3c1e5b7a48269c0d1e2f3a4b5c6d";
const link = (path: string) => `[DEPLOY_KEY](zuse-secret:${encodeURIComponent(path)})`;

test("a chip says where its value is", () => {
  const places: KeyPlace[] = [];
  const paths = [`/home/dev work/.zuse/pasted-keys/${FILE}`, `C:\\Users\\dev\\.zuse\\pasted-keys\\${FILE}`];
  const text = `Use ${paths.map(link).join(" and ")} with [A](zuse-secret:4f0c1f6e-6a2f)`;
  assert.equal(replaceKeys(text, (name, place) => (places.push(place), name)), "Use DEPLOY_KEY and DEPLOY_KEY with A");
  assert.deepEqual(places, [{ path: paths[0]! }, { path: paths[1]! }, { id: "4f0c1f6e-6a2f" }]);
});

test("a chip never names a file the store did not write", () => {
  for (const path of [
    "/home/dev/.ssh/id_ed25519",
    `/home/dev/.zuse/pasted-keys/../../.ssh/${FILE}`,
    `/home/dev/../other/.zuse/pasted-keys/${FILE}`,
    "/home/dev/.zuse/pasted-keys/id_ed25519",
    `/home/dev/.zuse/other/${FILE}`,
    `.zuse/pasted-keys/${FILE}`,
    `/home/dev\\pasted-keys\\${FILE}`,
    "C:\\Users\\dev\\.ssh\\id_ed25519",
  ]) {
    assert.equal(keyNames(link(path)), link(path));
    assert.equal(isKeyLink(link(path)), false);
  }
  assert.equal(keyNames("[A](zuse-secret:/%E0%A4%A)"), "[A](zuse-secret:/%E0%A4%A)");
});

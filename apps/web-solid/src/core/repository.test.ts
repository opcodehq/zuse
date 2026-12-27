import { test } from "node:test";
import assert from "node:assert/strict";
import type { Space } from "./protocol";
import { projectKey } from "./repository";

const space = (id: string, repositoryId: string | null, remoteRepository: string | null) =>
  ({ id, deviceId: id, path: `/${id}`, createdAt: "2026-12-01T00:00:00Z", repositoryId, remoteRepository }) as Space;

test("clones of one remote are one project whatever their history", () => {
  const full = space("a", "commit:abc", "github.com/Acme/app");
  const shallow = space("b", "github.com/acme/app", "github.com/acme/app");
  assert.equal(projectKey(full), "repo:github.com/acme/app");
  assert.equal(projectKey(shallow), projectKey(full));
  assert.notEqual(projectKey(space("c", "commit:abc", "github.com/other/app")), projectKey(full));
});

test("subfolders and repositories without a remote keep their own projects", () => {
  const remote = "github.com/acme/app";
  assert.equal(projectKey(space("a", "commit:abc:apps/web", remote)), "repo:github.com/acme/app:apps/web");
  assert.equal(projectKey(space("b", "github.com/acme/app:apps/web", remote)), "repo:github.com/acme/app:apps/web");
  assert.equal(projectKey(space("c", "commit:abc", null)), "repo:commit:abc");
  assert.equal(projectKey(space("d", null, null)), "d");
});

import { test } from "node:test";
import assert from "node:assert/strict";
import { repositoryKey } from "./repository";

test("cloud identities match HTTPS, SSH and scp checkout remotes", () => {
  for (const spelling of ["github.com/Example/Project", "HTTPS://github.com/Example/Project.GIT/", "git@github.com:Example/Project.git", "ssh://git@github.com:22/Example/Project.git"]) {
    assert.equal(repositoryKey(spelling), "github.com/example/project");
  }
  for (const spelling of [null, "commit:abc", "local:123", "/home/project", "github.com/project"]) assert.equal(repositoryKey(spelling), null);
});

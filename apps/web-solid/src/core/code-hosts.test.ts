import { test } from "node:test";
import assert from "node:assert/strict";
import { hostOfUrl, linksToChats, requestNoun, requestNumber } from "./code-hosts";

test("a link names its host by shape", () => {
  const cases = [
    ["https://github.com/a/b/pull/1", "github"],
    ["https://git.acme.dev/a/b/c/-/merge_requests/4", "gitlab"],
    ["https://bitbucket.org/a/b/pull-requests/4", "bitbucket"],
    ["https://codeberg.org/a/b/pulls/4", "gitea"],
    ["https://dev.azure.com/acme/Shop/_git/web/pullrequest/4", "azure"],
    ["https://example.com/a/b/pull/1", null],
    ["https://git.acme.dev/a/b/-/issues/4", null],
    ["not a link", null],
  ] as const;
  for (const [url, kind] of cases) assert.equal(hostOfUrl(url), kind, url);
});

test("numbers and words follow the host", () => {
  const gitlab = "https://gitlab.com/a/b/-/merge_requests/4";
  const github = "https://github.com/a/b/pull/4";
  assert.equal(requestNumber(gitlab, 4), "!4");
  assert.equal(requestNumber(github, 4), "#4");
  assert.equal(requestNoun(gitlab), "merge request");
  assert.equal(requestNoun(github), "pull request");
});

test("only GitHub activity reaches a chat", () => {
  assert.equal(linksToChats("https://github.com/a/b/pull/4"), true);
  assert.equal(linksToChats("https://bitbucket.org/a/b/pull-requests/4"), false);
});

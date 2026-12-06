import { test } from "node:test";
import assert from "node:assert/strict";
import { activityProjects, activityThreads, nextThread, recipeKey, validRecipe, type Computer, type Recipe } from "./model";
import type { Chat, Space } from "@/core/protocol";
const space = (computer: string, repositoryId: string | null = "commit:shared"): Space => ({ id: "project", deviceId: computer, path: `/${computer}/project`, name: "Project", repositoryId, gitDetected: true, createdAt: "2026-01-01T00:00:00Z" });
const chat = (computer: string, title: string): Chat => ({ id: "same-chat-id", spaceId: "project", deviceId: computer, title, archived: false, createdAt: "2026-01-01T00:00:00Z" });
const computer = (id: string, title: string): Computer => ({ id, label: id, recipe: { kind: "owner" }, snapshot: { deviceId: id, label: id, connected: true, synced: true, selected: "same-chat-id", activity: [{ id: "same-chat-id", shelf: "active", rank: 1, status: "idle" }], spaces: [space(id)], chats: [chat(id, title)], sessions: {}, dirty: false } });
test("repository filters retain each checkout's threads and owning computer", () => {
  const computers = [computer("macbook", "Fix login"), computer("server", "Deploy service")];
  assert.deepEqual(activityProjects(computers), [{ key: "repo:commit:shared", name: "Project" }]);
  assert.deepEqual(activityThreads(computers, "", "repo:commit:shared").map(row => [row.computer, row.title]), [["macbook", "Fix login"], ["server", "Deploy service"]]);
  assert.deepEqual(activityThreads(computers, "server deploy").map(row => row.computer), ["server"]);
});
test("project ids alone never merge unrelated computers and empty offline checkouts remain selectable", () => {
  const a = computer("macbook", "Local"), b = computer("server", "Remote");
  a.snapshot!.spaces = [space("macbook", null)]; b.snapshot!.spaces = [space("server", null)];
  b.snapshot!.connected = false; b.snapshot!.chats = [];
  const projects = activityProjects([a, b]);
  assert.deepEqual(projects.map(project => project.key), ["computer:macbook:project:project", "computer:server:project:project"]);
  assert.deepEqual(activityThreads([a, b], "", projects[1]!.key), []);
});
test("search excludes archived and foreign-device rows without confusing duplicate chat ids", () => {
  const a = computer("macbook", "Fix login");
  a.snapshot!.chats.push({ ...chat("server", "Foreign"), id: "foreign" }, { ...chat("macbook", "Archived"), id: "archived", archived: true });
  a.snapshot!.activity!.push({ id: "foreign", shelf: "active", rank: 2, status: "idle" }, { id: "archived", shelf: "active", rank: 3, status: "idle" });
  assert.deepEqual(activityThreads([a]).map(row => row.id), ["same-chat-id"]);
  assert.deepEqual(activityThreads([a], "foreign"), []);
  const order = [{ computer: "macbook", chat: "same-chat-id" }, { computer: "server", chat: "same-chat-id" }];
  assert.deepEqual(nextThread(order, order[0]!, true), order[1]);
  assert.deepEqual(nextThread(order, order[1]!, true), order[0]);
  assert.deepEqual(nextThread(order, order[0]!, false), order[1]);
  assert.equal(nextThread([], null, true), undefined);
});
test("saved recipes fence controller depth and carry public metadata instead of pairing capabilities", () => {
  const paired: Recipe = { kind: "paired", pairId: "a".repeat(32) };
  const target = { environmentId: "server", expectedSubject: "account", label: "Server" };
  const account: Recipe = { kind: "account", target, controller: paired };
  assert.equal(validRecipe(account), true);
  assert.equal(recipeKey(account), "account:account:server");
  assert.equal(JSON.stringify(account).includes("#pair="), false);
  assert.equal(validRecipe({ kind: "paired", pairId: "bad" }), false);
  assert.equal(validRecipe({ ...account, target: { ...target, expectedSubject: "" } }), false);
  let chain: Recipe = account;
  for (let index = 0; index < 4; index++) chain = { kind: "account", target, controller: chain };
  assert.equal(validRecipe(chain), false);
});

test("Activity merges shelves and recency across computers without losing colliding chat ids", () => {
  const a = computer("laptop", "Earlier thread");
  const b = computer("server", "Recent thread");
  a.snapshot!.activity = [{ id: "same-chat-id", shelf: "active", rank: 1, status: "idle" }];
  b.snapshot!.activity = [{ id: "same-chat-id", shelf: "active", rank: 2, status: "working" }];
  assert.deepEqual(activityThreads([a, b]).map(row => row.computer), ["server", "laptop"]);
  assert.deepEqual(activityThreads([a, b], "server recent").map(row => row.computer), ["server"]);
  a.snapshot!.activity[0]!.shelf = "pinned";
  assert.deepEqual(activityThreads([a, b]).map(row => row.computer), ["laptop", "server"]);
  b.snapshot!.connected = false;
  b.snapshot!.activity![0]!.shelf = "working";
  const offline = activityThreads([a, b])[1]!;
  assert.equal(offline.connected, false);
  assert.equal(offline.shelf, "active");
  assert.equal(offline.status, "idle");
  b.snapshot!.chats[0]!.archived = true;
  assert.equal(activityThreads([a, b]).length, 1);
});


test("cloud catalogs deduplicate within their owner and share repository filters with engine chats", () => {
  const a = computer("laptop", "Local thread"), b = computer("server", "Remote thread");
  b.snapshot!.activity = [];
  const cloud = { id: "cloud:workspace", workspaceId: "workspace", owner: { accountId: "account", organizationId: null }, title: "Cloud thread", project: "Project", projectKey: "repo:commit:shared", repository: "commit:shared", branch: "feature", provider: "", at: 3, shelf: "active" as const, rank: 3, status: "idle" as const };
  a.snapshot!.cloudActivity = [cloud]; b.snapshot!.cloudActivity = [cloud];
  assert.equal(activityThreads([a, b]).length, 2);
  assert.deepEqual(activityThreads([a, b])[0]!.source, { kind: "cloud", workspaceId: "workspace", owner: cloud.owner });
  assert.equal(activityThreads([a, b], "", "repo:commit:shared").length, 2);
  assert.equal(activityThreads([a, b], "", "repo:other").length, 0);
  assert.equal(activityProjects([a, b]).length, 1);
  b.snapshot!.cloudActivity = [{ ...cloud, owner: { accountId: "another-account", organizationId: null } }];
  assert.equal(activityThreads([a, b]).length, 3, "different owners retain their own cloud target");
  a.snapshot!.connected = false;
  b.snapshot!.cloudActivity = [cloud];
  assert.equal(activityThreads([a, b])[0]!.computer, "server", "an online catalog owns cloud actions");
});

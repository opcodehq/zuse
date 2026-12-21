import assert from "node:assert/strict";
import { describe, test } from "node:test";
import type { InternConfig } from "@/core/intern-types";
import { colors, mascots } from "./mascots";
import {
  applyInternTemplate,
  findInternTemplate,
  STARTER_TEMPLATES,
} from "./templates";

describe("Intern starter templates", () => {
  test("defines 4 unique templates with valid mascots, colors, and structured instructions", () => {
    assert.equal(STARTER_TEMPLATES.length, 4);
    const ids = new Set<string>();
    const names = new Set<string>();
    const mascotIds = new Set(mascots.map((m) => m.id));
    const colorIds = new Set(colors.map((c) => c.id));

    for (const template of STARTER_TEMPLATES) {
      assert.equal(ids.has(template.id), false);
      ids.add(template.id);
      assert.equal(names.has(template.name), false);
      names.add(template.name);

      assert.ok(template.label.trim().length > 0);
      assert.ok(template.tagline.trim().length > 0);
      assert.ok(template.suggestedSchedule.trim().length > 0);
      assert.ok(template.purpose.includes("Role:"));
      assert.ok(template.purpose.includes("Rules:"));
      assert.ok(template.purpose.includes("Suggested trigger & schedule:"));

      assert.equal(mascotIds.has(template.avatar.mascot), true);
      assert.equal(colorIds.has(template.avatar.color), true);
      assert.equal(findInternTemplate(template.id), template);
    }

    assert.equal(findInternTemplate("does-not-exist"), undefined);
  });

  test("pre-fills name, purpose, and avatar while preserving existing workspace config", () => {
    const base: InternConfig = {
      name: "",
      purpose: "",
      homeDeviceId: "dev-1",
      workerDeviceId: "dev-2",
      repositories: [{ deviceId: "dev-1", spaceId: "space-1" }],
      coordinatorModel: { harness: "claude-code", model: "sonnet" },
      maxConcurrentWorkers: 8,
      maxFollowups: 2,
      weeklyReview: true,
      autoMemory: false,
      avatar: { mascot: "bolt", color: "coral" },
      avatarImage: "data:image/png;base64,AAAA",
    };

    const template = findInternTemplate("slack-bug-triager");
    assert.ok(template);
    const filled = applyInternTemplate(base, template);

    assert.equal(filled.name, template.name);
    assert.equal(filled.purpose, template.purpose);
    assert.deepEqual(filled.avatar, template.avatar);
    assert.equal(filled.avatarImage, undefined);
    assert.equal(filled.homeDeviceId, "dev-1");
    assert.equal(filled.workerDeviceId, "dev-2");
    assert.deepEqual(filled.repositories, base.repositories);
    assert.deepEqual(filled.coordinatorModel, base.coordinatorModel);
    assert.equal(filled.maxConcurrentWorkers, 8);
    assert.equal(filled.maxFollowups, 2);
    assert.equal(filled.weeklyReview, true);
    assert.equal(filled.autoMemory, false);
  });
});

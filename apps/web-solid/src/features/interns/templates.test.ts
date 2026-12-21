import { describe, expect, it } from "bun:test";
import type { InternConfig } from "@/core/intern-types";
import { colors, mascots } from "./mascots";
import {
  applyInternTemplate,
  findInternTemplate,
  STARTER_TEMPLATES,
} from "./templates";

describe("Intern starter templates", () => {
  it("defines 4 unique templates with valid mascots, colors, and structured instructions", () => {
    expect(STARTER_TEMPLATES).toHaveLength(4);
    const ids = new Set<string>();
    const names = new Set<string>();
    const mascotIds = new Set(mascots.map((m) => m.id));
    const colorIds = new Set(colors.map((c) => c.id));

    for (const template of STARTER_TEMPLATES) {
      expect(ids.has(template.id)).toBe(false);
      ids.add(template.id);
      expect(names.has(template.name)).toBe(false);
      names.add(template.name);

      expect(template.label.trim().length).toBeGreaterThan(0);
      expect(template.tagline.trim().length).toBeGreaterThan(0);
      expect(template.suggestedSchedule.trim().length).toBeGreaterThan(0);
      expect(template.purpose).toContain("Role:");
      expect(template.purpose).toContain("Rules:");
      expect(template.purpose).toContain("Suggested trigger & schedule:");

      expect(mascotIds.has(template.avatar.mascot)).toBe(true);
      expect(colorIds.has(template.avatar.color)).toBe(true);
      expect(findInternTemplate(template.id)).toBe(template);
    }

    expect(findInternTemplate("does-not-exist")).toBeUndefined();
  });

  it("pre-fills name, purpose, and avatar while preserving existing workspace config", () => {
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

    const template = findInternTemplate("slack-bug-triager")!;
    const filled = applyInternTemplate(base, template);

    expect(filled.name).toBe(template.name);
    expect(filled.purpose).toBe(template.purpose);
    expect(filled.avatar).toEqual(template.avatar);
    expect(filled.avatarImage).toBeUndefined();
    expect(filled.homeDeviceId).toBe("dev-1");
    expect(filled.workerDeviceId).toBe("dev-2");
    expect(filled.repositories).toEqual(base.repositories);
    expect(filled.coordinatorModel).toEqual(base.coordinatorModel);
    expect(filled.maxConcurrentWorkers).toBe(8);
    expect(filled.maxFollowups).toBe(2);
    expect(filled.weeklyReview).toBe(true);
    expect(filled.autoMemory).toBe(false);
  });
});

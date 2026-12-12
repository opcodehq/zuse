import assert from "node:assert/strict";
import { test } from "node:test";
import { mascots } from "./mascots";
import { mascotOutline } from "./mascot-surface";

const vertices = (outline: string) => outline.slice(1, -1).split("L").map(p => p.split(" ").map(Number));

test("each character has one closed, stable, stair-stepped perimeter", () => {
  const outlines = new Set<string>();
  for (const character of mascots) {
    const outline = mascotOutline(character);
    assert.equal(outline, mascotOutline(character));
    assert.match(outline, /^M[-.0-9 L]+Z$/);
    const points = vertices(outline);
    for (const [i, point] of points.entries()) {
      const next = points[(i + 1) % points.length]!;
      assert.ok(point[0] === next[0] || point[1] === next[1]);
    }
    outlines.add(outline);
  }
  assert.equal(outlines.size, mascots.length);
});

test("the wide, tall and round picker options retain their configured proportions", () => {
  const aspect = (id: string) => {
    const character = mascots.find(m => m.id === id)!;
    const points = vertices(mascotOutline(character));
    const extent = (axis: number) => Math.max(...points.map(p => Math.abs(p[axis]!)));
    return extent(0) / extent(1);
  };
  assert.ok(aspect("shade") > 1.4);
  assert.ok(aspect("squire") < .8);
  assert.equal(aspect("hex"), 1);
});

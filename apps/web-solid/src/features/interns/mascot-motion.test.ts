import assert from "node:assert/strict";
import { test } from "node:test";
import { draw } from "./mascot-draw";
import { actPose, Animator, type Act } from "./mascot-motion";
import parity from "./mascot-parity.json";
import { colors, mascots } from "./mascots";
import type { Point } from "./mascot-shapes";

test("every frame matches the Rust engine's", () => {
  for (const { mascot: id, color, from, to, at, look, layers } of parity) {
    const animator = new Animator(mascots.find(m => m.id === id)!, from as Act, 90);
    animator.set(to as Act, 100, look as Point, [0, 0]);
    const drawn = draw(animator.pose(100 + at, look as Point, look as Point), colors.find(c => c.id === color)!.body);
    const name = `${id} ${from} to ${to} at ${at}`;
    assert.equal(drawn.length, layers.length, name);
    for (const [i, layer] of drawn.entries()) {
      const [xs, ys] = [layer.points.map(p => p[0]), layer.points.map(p => p[1])];
      const [fill, ...bounds] = layers[i]!;
      assert.equal(layer.color, fill, `${name}, layer ${i}`);
      for (const [k, v] of [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)].entries())
        assert.ok(Math.abs(v - bounds[k]!) < 0.11, `${name}, layer ${i}: ${v} is not ${bounds[k]}`);
    }
  }
});

test("quick changes do not pile up", () => {
  const acts: Act[] = ["building", "delegating", "done", "searching"];
  const animator = new Animator(mascots[0]!, "idle", 0);
  let most = 0;
  for (let step = 0; step < 400; step++) {
    const now = step * 0.1;
    animator.set(acts[step % acts.length]!, now);
    const pose = animator.pose(now + 0.05);
    most = Math.max(most, pose.dots.length + pose.arcs.length + pose.marks.length);
  }
  assert.ok(most < 120, `${most} things to draw`);
});

test("an idle mascot holds still between its moments", () => {
  for (const mascot of mascots) assert.deepEqual(actPose(mascot, "idle", 3.5), actPose(mascot, "idle", 5.4));
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { ActivityMotion, expression } from "./activity-motion";

test("active expressions use gaze and capsules, with a small radar core only for search", () => {
  assert.equal(expression("search", 0).eyes, 0);
  assert.ok(expression("search", 0).core < .6);
  assert.equal(expression("webSearch", 0).radar, 1);
  assert.equal(expression("wait", 0).orbit, 1);
  assert.ok(expression("read", 0).gaze < 0 && expression("read", 1).gaze > 0);
  assert.ok(expression("stream", 0).tilt < 0);
  assert.ok(expression("edit", 0).width > expression("edit", 0).height);
  assert.ok(expression("command", 0).height > expression("stream", 0).height);
});

test("a reading glance moves continuously into writing without resetting the eyes", () => {
  const motion = new ActivityMotion("read", 0);
  const before = motion.frame(0, "read");
  assert.deepEqual(motion.frame(0, "stream"), before);
  const midway = motion.frame(32, "stream");
  assert.ok(midway.gaze > before.gaze && midway.gaze < expression("stream", .032).gaze);
});

test("thinking separates into a traveling wave and reforms the same face", () => {
  const motion = new ActivityMotion("thinking", 0);
  const start = motion.frame(0, "thinking");
  const dots = motion.frame(1650, "thinking");
  assert.equal(dots.morph, 1);
  assert.deepEqual(dots.dots.map(dot => dot.x), [-14, 0, 14]);
  assert.ok(dots.dots[0]!.size > dots.dots[2]!.size);
  assert.equal(motion.frame(1970, "thinking").dots[2]!.y, -5);
  assert.deepEqual(motion.frame(3800, "thinking"), start);
});

test("a tool starting mid-morph preserves the current pose and settles at different refresh rates", () => {
  for (const fps of [30, 60, 120]) {
    const motion = new ActivityMotion("thinking", 0);
    const pose = motion.frame(1600, "thinking");
    assert.deepEqual(motion.frame(1600, "read"), pose);
    for (let i = 1; i <= fps; i++) motion.frame(1600 + i * 1000 / fps, "read");
    const working = motion.frame(2600, "read");
    assert.ok(working.morph < .001);
    assert.ok(Math.abs(working.size - 1) < .001);
    assert.ok(working.work > .999);
    assert.deepEqual(motion.frame(2600, "thinking"), working);
  }
});

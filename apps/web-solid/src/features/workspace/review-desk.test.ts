// @ts-expect-error The project has no types for bun:test; `bun test` provides the module.
import { describe, expect, test } from "bun:test";
import type { PullRequestReview, ReviewEdit, ReviewReply } from "./pull-request-review";
import { ReviewDesk, type PickedLines } from "./review-desk";

const LINES: PickedLines = { path: "src/cart.ts", side: "new", startLine: 3, line: 4, headRefOid: "head", baseRefOid: "base" };
const lost = new Error("closed");

/** An engine that keeps one review, and the desk that follows it. With `live`, what an edit changed shows soon after its answer. */
function setUp({ live = false } = {}) {
  const review: PullRequestReview = { url: "u", revision: 0, summary: "", drafts: [], access: { login: "alex" }, files: {} };
  const calls: { method: string; params: Record<string, unknown> }[] = [];
  const answers: ((call: { method: string }) => Promise<ReviewReply> | undefined)[] = [];
  let posted = 0, ids = 0;
  const apply = (edit: ReviewEdit) => {
    const known = "id" in edit ? review.drafts.find((draft) => draft.id === edit.id) : undefined;
    if (edit.kind === "summary") review.summary = edit.body;
    else if (edit.kind === "text") {
      if (!known) throw new Error("This comment was sent or deleted in another window.");
      known.body = edit.body;
    }
    else if (edit.kind === "remove") review.drafts = review.drafts.filter((draft) => draft !== known);
    else if (edit.kind === "comment") review.drafts.push({ id: edit.id, body: edit.body, misplaced: edit.misplaced, place: { kind: "lines", path: edit.path, side: edit.side, startLine: edit.startLine, line: edit.line, headRefOid: edit.headRefOid, baseRefOid: edit.baseRefOid } });
    else if (edit.kind === "reply") review.drafts.push({ id: edit.id, body: edit.body, place: { kind: "reply", threadId: edit.threadId } });
    review.revision += 1;
  };
  const desk = new ReviewDesk(
    {
      call: async (method, params) => {
        calls.push(structuredClone({ method, params }));
        const answer = answers.shift()?.({ method });
        if (answer) return answer;
        if (method === "EditPullRequestReview") {
          apply(params.edit as ReviewEdit);
          if (live) setTimeout(frame);
        }
        return { revision: review.revision };
      },
      unanswered: (error) => error === lost,
      changed: () => {},
      posted: () => posted++,
    },
    () => `d${++ids}`,
  );
  const frame = (change: Partial<PullRequestReview> = {}) => desk.accept(structuredClone(Object.assign(review, change)));
  frame();
  return { desk, review, calls, answers, frame, posted: () => posted, methods: () => calls.map((call) => call.method) };
}

describe("writing", () => {
  test("only text reaches the engine, and what was typed last wins", async () => {
    const { desk, review, calls } = setUp();
    const id = desk.commentOn(LINES);
    expect(desk.placed()).toEqual([{ key: "draft:d1", path: "src/cart.ts", side: "new", line: 4 }]);
    expect(await desk.flush()).toBe(true);
    expect(calls).toEqual([]);
    desk.type(id, "Rou");
    desk.type(id, "Round this");
    expect(desk.ready).toEqual(["d1"]);
    await desk.flush();
    desk.type(id, "Round this up");
    await desk.flush();
    expect(calls.map((call) => (call.params.edit as ReviewEdit).kind)).toEqual(["comment", "text"]);
    expect(review.drafts.map((draft) => draft.body)).toEqual(["Round this up"]);
  });

  test("the same lines open the same comment", () => {
    const { desk } = setUp();
    expect(desk.commentOn(LINES)).toBe(desk.commentOn({ ...LINES }));
  });

  test("an empty comment goes away, and a written one stays as a draft", async () => {
    const { desk, frame, calls } = setUp();
    desk.done(desk.commentOn(LINES));
    expect(desk.placed()).toEqual([]);
    const id = desk.commentOn(LINES);
    desk.type(id, "Kept");
    desk.done(id);
    expect(desk.isOpen(id)).toBe(false);
    await desk.flush();
    frame();
    expect(desk.placed()).toHaveLength(1);
    expect(desk.text(id)).toBe("Kept");
    expect(calls).toHaveLength(1);
  });

  test("a frame from before the last save doesn't bring back older text", async () => {
    const { desk, review, frame } = setUp();
    const older = structuredClone(review);
    desk.summarize("Looks good");
    await desk.flush();
    desk.accept(older);
    expect(desk.summary).toBe("Looks good");
    frame({ summary: "Changed elsewhere", revision: 9 });
    expect(desk.summary).toBe("Changed elsewhere");
  });

  test("text typed into a comment that was sent elsewhere becomes a new comment", async () => {
    const { desk, frame } = setUp();
    const id = desk.commentOn(LINES);
    desk.type(id, "First");
    await desk.flush();
    frame();
    desk.type(id, "First and more");
    frame({ drafts: [], revision: 5 });
    const [card] = desk.placed();
    expect(card?.key).toBe("draft:d2");
    expect(desk.text("d2")).toBe("First and more");
  });

  test("it stays on the commit its lines were counted in", async () => {
    const { desk, frame, calls } = setUp();
    const id = desk.commentOn(LINES);
    desk.type(id, "First");
    await desk.flush();
    frame();
    desk.type(id, "First and more");
    frame({ drafts: [], revision: 5 });
    await desk.flush();
    expect(calls.at(-1)?.params.edit).toMatchObject({ kind: "comment", id: "d2", line: 4, headRefOid: "head", baseRefOid: "base" });
  });

  test("text for a comment that lost its lines is kept without a place", async () => {
    const { desk, review, frame } = setUp();
    const id = desk.commentOn(LINES);
    desk.type(id, "First");
    await desk.flush();
    frame({ drafts: review.drafts.map((draft) => ({ ...draft, misplaced: true })) });
    desk.type(id, "First and more");
    frame({ drafts: [], revision: 5 });
    expect(desk.placed()).toEqual([]);
    expect(desk.ready).toEqual([]);
    await desk.flush();
    frame();
    expect(desk.misplaced.map((draft) => draft.body)).toEqual(["First and more"]);
  });

  test("text the engine refused, because the comment is gone, becomes a new comment once that shows", async () => {
    const { desk, review, frame } = setUp();
    const id = desk.commentOn(LINES);
    desk.type(id, "First");
    await desk.flush();
    frame();
    // Deleted in another window, and the frame that says so is late.
    review.drafts = [];
    desk.type(id, "First and more");
    expect(await desk.flush()).toBe(false);
    expect(desk.text(id)).toBe("First and more");
    frame({ revision: 5 });
    expect(desk.text("d2")).toBe("First and more");
    expect(desk.problem).toBeNull();
  });

  test("an open comment shows what another window wrote, unless something new was typed", async () => {
    const { desk, review, frame } = setUp();
    const id = desk.commentOn(LINES);
    desk.type(id, "Mine");
    await desk.flush();
    frame();
    const elsewhere = (body: string, revision: number) => frame({ revision, drafts: review.drafts.map((draft) => ({ ...draft, body })) });
    elsewhere("Theirs", 5);
    expect(desk.text(id)).toBe("Theirs");
    desk.type(id, "Theirs, and mine");
    elsewhere("Theirs again", 6);
    expect(desk.text(id)).toBe("Theirs, and mine");
  });

  test("a summary changed elsewhere while this one is being saved shows when that ends", async () => {
    const { desk, frame, answers } = setUp();
    desk.summarize("Mine");
    answers.push(async () => (frame({ summary: "Theirs", revision: 5 }), { revision: 4 }));
    await desk.flush();
    expect(desk.summary).toBe("Theirs");
  });
});

describe("posting", () => {
  test("saves what is on screen, then names the revision it saved", async () => {
    const { desk, calls } = setUp({ live: true });
    desk.type(desk.commentOn(LINES), "Round this");
    desk.pick("requestChanges");
    await desk.post(null, "head");
    expect(calls.at(-1)).toEqual({ method: "SendPullRequestReview", params: { headRefOid: "head", what: { kind: "review", verdict: "requestChanges", revision: 1 } } });
  });

  test("the verdict is the one that was pressed", async () => {
    const { desk, calls } = setUp({ live: true });
    desk.type(desk.commentOn(LINES), "Round this");
    desk.pick("requestChanges");
    const posting = desk.post(null, "head");
    desk.pick("approve");
    await posting;
    expect(calls.at(-1)?.params.what).toMatchObject({ verdict: "requestChanges" });
  });

  test("nothing is sent when another window changed the review during the press", async () => {
    const { desk, frame, answers, methods } = setUp();
    desk.summarize("Mine");
    answers.push(async () => (frame({ summary: "Theirs", revision: 5 }), { revision: 4 }));
    await desk.post(null, "head");
    expect(methods()).toEqual(["EditPullRequestReview"]);
    expect(desk.problem).toContain("another window");
    expect(desk.summary).toBe("Theirs");
  });

  test("nothing is sent before a change made elsewhere shows here, even when the engine's answer counts it already", async () => {
    const { desk, review, answers, methods } = setUp({ live: true });
    desk.type(desk.commentOn(LINES), "Round this");
    answers.push(() => {
      Object.assign(review, { summary: "Theirs", revision: review.revision + 1 });
      return undefined;
    });
    await desk.post(null, "head");
    expect(methods()).toEqual(["EditPullRequestReview"]);
    expect(desk.problem).toContain("another window");
    expect(desk.summary).toBe("Theirs");
  });

  test("pressing again saves what was refused before", async () => {
    const { desk, answers, methods } = setUp({ live: true });
    const id = desk.commentOn(LINES);
    desk.type(id, "Round this");
    answers.push(() => Promise.reject(new Error("The disk is full.")));
    await desk.post(id, "head");
    expect(desk.problem).toBe("The disk is full.");
    await desk.post(id, "head");
    expect(methods()).toEqual(["EditPullRequestReview", "EditPullRequestReview", "SendPullRequestReview"]);
  });

  test("why one text was refused still shows after another one was saved", async () => {
    const { desk, answers, methods } = setUp({ live: true });
    const refused = desk.commentOn(LINES);
    desk.type(refused, "Round this");
    const saved = desk.commentOn({ ...LINES, startLine: 1, line: 1 });
    desk.type(saved, "And this");
    answers.push(
      () => Promise.reject(new Error("The disk is full.")),
      () => new Promise((resolve) => setTimeout(() => resolve({ revision: 0 }), 5)),
    );
    await desk.post(null, "head");
    expect(desk.problem).toBe("The disk is full.");
    expect(methods()).toEqual(["EditPullRequestReview", "EditPullRequestReview"]);
  });

  test("new commits that weren't on screen are read when nothing was sent because of them", async () => {
    const { desk, answers, posted } = setUp();
    desk.pick("approve");
    answers.push(async () => ({ revision: 0, problem: { kind: "newCommits" } }));
    await desk.post(null, "head");
    expect(desk.problem).toContain("new commits");
    expect(posted()).toBe(1);
  });

  test("a second press before the answer does nothing", async () => {
    const { desk, methods } = setUp();
    desk.pick("approve");
    await Promise.all([desk.post(null, "head"), desk.post(null, "head")]);
    expect(methods()).toEqual(["SendPullRequestReview"]);
  });

  test("nothing is sent when the text couldn't be saved", async () => {
    const { desk, answers, methods } = setUp();
    const id = desk.commentOn(LINES);
    desk.type(id, "Round this");
    answers.push(() => Promise.reject(lost));
    await desk.post(id, "head");
    expect(methods()).toEqual(["EditPullRequestReview"]);
    expect(desk.problem).toContain("isn’t saved yet");
    expect(desk.text(id)).toBe("Round this");
    expect(desk.busy).toBe(false);
  });

  test("a lost answer doesn't claim that nothing was posted", async () => {
    const { desk, answers } = setUp();
    desk.pick("approve");
    answers.push(() => Promise.reject(lost));
    await desk.post(null, "head");
    expect(desk.problem).toContain("whether it was posted");
  });

  test("a sent review resets the verdict and reads the page again", () => {
    const { desk, frame, posted } = setUp();
    desk.pick("approve");
    frame({ sent: { verdict: "approve", comments: 0, url: "", at: 1 } });
    expect(desk.verdict).toBe("comment");
    expect(posted()).toBe(1);
    frame();
    expect(posted()).toBe(1);
  });

  test("a problem can be put away until the next one", () => {
    const { desk, frame } = setUp();
    frame({ problem: { kind: "rateLimited" } });
    expect(desk.problem).toContain("limit");
    desk.dismiss();
    expect(desk.problem).toBeNull();
    frame({ problem: { kind: "offline" } });
    expect(desk.problem).toContain("reached");
  });
});

describe("GitHub's own state", () => {
  test("viewed shows at once, and goes back when GitHub refuses", async () => {
    const { desk, answers } = setUp();
    const marking = desk.setViewed("a.ts", true);
    expect(desk.viewed("a.ts")).toBe("viewed");
    await marking;
    expect(desk.viewed("a.ts")).toBe("viewed");
    answers.push(() => Promise.resolve({ revision: 0, problem: { kind: "rateLimited" } }));
    await desk.setViewed("b.ts", true);
    expect(desk.viewed("b.ts")).toBeUndefined();
  });

  test("a mark made on GitHub wins once this one was read back", async () => {
    const { desk, frame } = setUp();
    await desk.setViewed("a.ts", true);
    frame({ files: { "a.ts": "viewed" } });
    frame({ files: { "a.ts": "changed" } });
    expect(desk.viewed("a.ts")).toBe("changed");
  });

  test("it wins as well when the review said so before the answer came", async () => {
    const { desk, frame, answers } = setUp();
    answers.push(async () => (frame({ files: { "a.ts": "viewed" } }), { revision: 0 }));
    await desk.setViewed("a.ts", true);
    frame({ files: { "a.ts": "changed" } });
    expect(desk.viewed("a.ts")).toBe("changed");
  });

  test("a resolved thread stays resolved until the threads are read again", async () => {
    const { desk, posted } = setUp();
    await desk.resolve("T1", true);
    expect(desk.resolved("T1")).toBe(true);
    expect(posted()).toBe(1);
    desk.threadsRead();
    expect(desk.resolved("T1")).toBeUndefined();
  });

  test("someone who may not comment isn't offered to", () => {
    const { desk, frame } = setUp();
    expect(desk.canComment).toBe(true);
    frame({ access: { login: "alex", blocked: "locked" } });
    expect(desk.canComment).toBe(false);
  });
});

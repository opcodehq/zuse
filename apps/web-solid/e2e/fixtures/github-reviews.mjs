// Reviews on the stand-in GitHub: pending reviews only their author sees, threads, replies, and the
// files someone viewed. Rows are plain objects on the pull request, so a script can set them up.

let ids = 0;
export const comment = (login, body, extra = {}) => ({ id: `C${++ids}`, login, body, at: "2026-12-20T10:00:00Z", ...extra });
export const thread = (path, line, comments, extra = {}) => ({ id: `T${++ids}`, path, line, side: "RIGHT", comments, ...extra });

/** Every line a comment can sit on, as `side:path:line`. */
function linesOf(diff) {
  const lines = new Set();
  let path = "", old = 0, now = 0;
  for (const row of diff.split("\n")) {
    if (row.startsWith("--- ")) path = row.slice(6);
    // A deleted file keeps its old name.
    else if (row.startsWith("+++ ")) path = row === "+++ /dev/null" ? path : row.slice(6);
    else if (row.startsWith("diff ") || row.startsWith("index ")) continue;
    else if (row.startsWith("@@")) [, old, now] = row.match(/-(\d+)(?:,\d+)? \+(\d+)/).map(Number);
    else {
      if (row[0] === "-" || row[0] === " ") lines.add(`LEFT:${path}:${old++}`);
      if (row[0] === "+" || row[0] === " ") lines.add(`RIGHT:${path}:${now++}`);
    }
  }
  return lines;
}

/** `login` is who the engine is signed in as; `diff(pr)` and `files(pr)` read the pull request. */
export function createReviews({ login, prs, diff, files, head, url, writes }) {
  const state = {
    /** Lose the answer to the next publishing of a review: "before" or "after" GitHub did it. */
    loseNext: null,
    /** Refuse everything, as GitHub does past its rate limit. */
    limited: false,
    /** Requests wait for this promise. */
    hold: null,
  };
  const reviewsOf = (pr) => (pr.reviews ??= []);
  const threadsOf = (pr) => (pr.threads ??= []);
  const find = (id) => {
    for (const pr of prs.values()) for (const review of reviewsOf(pr)) if (review.id === id) return { pr, review };
    return null;
  };
  const visible = (pr, entry) => !entry.review || reviewsOf(pr).find((review) => review.id === entry.review)?.state !== "PENDING" || entry.login === login;
  const actor = (name) => ({ login: name, avatarUrl: null });
  const page = { hasNextPage: false, endCursor: null };
  const link = (pr, id) => `${url(pr.number)}#discussion_${id}`;
  const commentNode = (pr, entry) => ({ id: entry.id, url: link(pr, entry.id), body: entry.body, createdAt: entry.at, diffHunk: entry.hunk ?? "", author: actor(entry.login), viewerDidAuthor: entry.login === login, state: reviewsOf(pr).find((review) => review.id === entry.review)?.state === "PENDING" ? "PENDING" : "SUBMITTED", replyTo: null });

  const mutate = (pr, action, input) => {
    if (action === "addPullRequestReview") {
      if (reviewsOf(pr).some((review) => review.state === "PENDING" && review.login === login)) throw new Error("User can only have one pending review per pull request");
      const review = { id: `R${++ids}`, login, state: "PENDING", body: "", at: new Date().toISOString() };
      reviewsOf(pr).push(review);
      return { pullRequestReview: { id: review.id } };
    }
    if (action === "addPullRequestReviewThread") {
      const { pr, review } = find(input.pullRequestReviewId);
      if (!linesOf(diff(pr)).has(`${input.side}:${input.path}:${input.line}`)) return { placed: null };
      const row = thread(input.path, input.line, [comment(login, input.body, { review: review.id, at: new Date().toISOString() })], { side: input.side, startLine: input.startLine ?? null });
      threadsOf(pr).push(row);
      return { placed: { id: row.id } };
    }
    if (action === "addPullRequestReviewThreadReply") {
      const { pr, review } = find(input.pullRequestReviewId);
      const row = threadsOf(pr).find((known) => known.id === input.pullRequestReviewThreadId);
      const reply = comment(login, input.body, { review: review.id, at: new Date().toISOString() });
      row.comments.push(reply);
      return { placed: { id: reply.id } };
    }
    return {};
  };

  return {
    state,
    /** Reviews others can see, for the pull request itself. */
    listed: (pr) => reviewsOf(pr).filter((review) => review.state !== "PENDING").map((review) => ({ id: review.id, url: link(pr, review.id), body: review.body, state: review.state, submittedAt: review.at, createdAt: review.at, author: actor(review.login) })),
    /** Whether a request is Zuse reviewing, and not only reading a pull request. */
    about: (query) => /viewerViewedState|(add|submit|delete)PullRequestReview|on PullRequestReview \{|esolveReviewThread\(|FileAsViewed/.test(query),
    /** Answers what is about reviews; null for everything else. `lost` cuts the connection. */
    graphql(query, variables) {
      const pr = prs.get(+(variables.number ?? String(variables.pull ?? "").slice(3)));
      if (query.includes("submitPullRequestReview")) {
        const lose = state.loseNext;
        state.loseNext = null;
        const { pr, review } = find(variables.id);
        if (lose === "before") return { lost: true };
        review.state = { COMMENT: "COMMENTED", APPROVE: "APPROVED", REQUEST_CHANGES: "CHANGES_REQUESTED" }[variables.event];
        review.body = variables.body ?? "";
        review.at = new Date().toISOString();
        pr.updated = Date.now();
        writes.push(`review #${pr.number} ${variables.event}`);
        return lose ? { lost: true } : { data: { submitPullRequestReview: { pullRequestReview: { url: link(pr, review.id) } } } };
      }
      if (query.includes("deletePullRequestReview")) {
        const { pr, review } = find(variables.id);
        if (review.state !== "PENDING") return { data: { deletePullRequestReview: null }, errors: [{ message: "Can not delete a non-pending pull request review" }] };
        pr.reviews = reviewsOf(pr).filter((known) => known !== review);
        for (const row of threadsOf(pr)) row.comments = row.comments.filter((entry) => entry.review !== review.id);
        pr.threads = threadsOf(pr).filter((row) => row.comments.length);
        return { data: { deletePullRequestReview: { pullRequestReview: { id: review.id } } } };
      }
      if (query.includes("esolveReviewThread")) {
        for (const pr of prs.values()) for (const row of threadsOf(pr)) if (row.id === variables.id) row.resolved = query.includes("{ resolveReviewThread");
        return { data: {} };
      }
      if (query.includes("FileAsViewed")) {
        pr.viewed ??= {};
        for (const [key, path] of Object.entries(variables)) if (key !== "pull") pr.viewed[path] = query.includes("unmark") ? "UNVIEWED" : "VIEWED";
        writes.push(`viewed #${pr.number}`);
        return { data: {} };
      }
      if (query.includes("addPullRequestReview(")) return { data: { addPullRequestReview: mutate(pr, "addPullRequestReview") } };
      if (query.includes("addPullRequestReviewThread")) {
        const actions = [...query.matchAll(/(c\d+): (\w+)\(input:\$(i\d+)\)/g)];
        return { data: Object.fromEntries(actions.map(([, field, action, input]) => [field, mutate(null, action, variables[input])])) };
      }
      if (query.includes("on PullRequestReview {")) {
        const found = find(variables.id);
        return { data: { node: found && { state: found.review.state, url: link(found.pr, found.review.id) } } };
      }
      if (query.includes("viewerViewedState")) {
        const pending = reviewsOf(pr).filter((review) => review.state === "PENDING" && review.login === login);
        const count = (review) => threadsOf(pr).flatMap((row) => row.comments).filter((entry) => entry.review === review.id).length;
        return {
          data: {
            viewer: { login },
            repository: {
              isArchived: !!pr.archived,
              viewerPermission: "WRITE",
              pullRequest: {
                id: `PR_${pr.number}`, headRefOid: head(pr), baseRefOid: null, locked: !!pr.locked, viewerDidAuthor: (pr.author ?? login) === login,
                reviews: { nodes: pending.map((review) => ({ id: review.id, body: review.body, viewerDidAuthor: true, comments: { totalCount: count(review) } })) },
                files: { pageInfo: page, nodes: files(pr).map(({ path }) => ({ path, viewerViewedState: pr.viewed?.[path] ?? "UNVIEWED" })) },
              },
            },
          },
        };
      }
      if (query.includes("reviewThreads(first:100")) {
        const nodes = threadsOf(pr).map((row) => ({ ...row, comments: row.comments.filter((entry) => visible(pr, entry)) })).filter((row) => row.comments.length);
        return {
          data: {
            repository: {
              pullRequest: {
                reviewThreads: {
                  pageInfo: page,
                  nodes: nodes.map((row) => ({
                    id: row.id, isResolved: !!row.resolved, isOutdated: !!row.outdated, viewerCanReply: true, viewerCanResolve: !row.resolved, viewerCanUnresolve: !!row.resolved,
                    path: row.path, line: row.outdated ? null : row.line, startLine: row.startLine ?? null, originalLine: row.line, originalStartLine: row.startLine ?? null, diffSide: row.side, startDiffSide: row.side,
                    comments: { pageInfo: page, nodes: row.comments.map((entry) => commentNode(pr, entry)) },
                  })),
                },
              },
            },
          },
        };
      }
      return null;
    },
  };
}

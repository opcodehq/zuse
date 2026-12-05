// UI-only fixture: real review page and sidebar navigation, simulated RPC, no GitHub/model writes.
import { render } from "@solidjs/web";
import { flush, createSignal } from "solid-js";
import { rpc } from "@/core/connection";
import { setState } from "@/core/store";
import { setView, view } from "@/core/view";
import { PullRequest } from "@/features/workspace/PullRequest";
import { setWorkspace } from "@/features/workspace/store";

import { draftFor } from "@/features/composer/drafts";
import type { Run } from "@/features/reviews/model";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/shell/shell.css";
import "@/features/workspace/workspace.css";

const device = "review-runner";
const remote = "other-runner";
const setTheme = (theme: "dark" | "light") => {
  setView((d) => {
    d.preferences.theme = theme;
  });
  document.documentElement.dataset.theme = theme;
  flush();
};
setTheme(new URLSearchParams(location.search).get("theme") === "light" ? "light" : "dark");
setState((d) => {
  d.localDeviceId = device;
  d.connection = { kind: "connected" };
  d.epoch = 1;
  d.devices = {
    [device]: {
      id: device,
      name: "Swaraj’s computer",
      hostname: "review-runner",
      platform: "linux",
      lastSeen: Date.now(),
    },
    [remote]: {
      id: remote,
      name: "Other computer",
      hostname: "other-runner",
      platform: "linux",
      lastSeen: Date.now(),
    },
  } as typeof d.devices;
});
const CHAT = "linked-payment-chat";
setState((d) => {
  d.chats = {
    [CHAT]: {
      id: CHAT,
      deviceId: device,
      title: "Payment retry handling",
      archived: false,
      cwd: "/repo",
      createdAt: new Date().toISOString(),
      config: { harness: "codex" },
    },
  } as typeof d.chats;
});
setView((d) => {
  d.selectedChatId = CHAT;
  d.route = {
    kind: "chat",
  };
});
const HEAD = "a".repeat(40);
const PATCH =
  "diff --git a/src/payments/retry.ts b/src/payments/retry.ts\n--- a/src/payments/retry.ts\n+++ b/src/payments/retry.ts\n@@ -1,3 +1,4 @@\n export function retry(request, originalKey) {\n-  return sendPayment(request, originalKey);\n+  return sendPayment(request, randomUUID());\n+        if (request.attempt > 1) logger.warn(\"retrying the payment with a fresh idempotency key\", { attempt: request.attempt, customer: request.customerId, amount: request.amount });\n }\n";
const REVIEW_URL = "https://github.com/acme/payments/pull/42#pullrequestreview-1";
const STEPS = [
  "Fetching acme/payments#42",
  "Looking for problems across 1 changed file",
  "Reading src/payments/retry.ts",
  "Searching for \u201csendPayment\u201d",
  "Tracing callers and dependencies",
  "Double-checking: Retry can charge the customer twice",
];
// What GitHub shows once the review is posted: one inline comment plus the commit status.
let posted = false;
const postedComment = {
  id: "c1",
  url: `${REVIEW_URL}-c1`,
  author: { login: "swaraj" },
  body: "### Retry can charge the customer twice\n\n_High severity_\n\nA timeout retries the payment with a new idempotency key.\n\n**Suggested fix:** Reuse the original idempotency key across retries.\n\n<details><summary>Prompt for AI agents</summary>\n\n```\nIn src/payments/retry.ts around line 2: reuse the original key.\n```\n\n</details>\n<!-- zuse-finding:finding-retry -->",
  state: "COMMENTED",
  createdAt: new Date().toISOString(),
  submittedAt: new Date().toISOString(),
  diffHunk: "",
};
const initialUrl = "https://github.com/acme/payments/pull/42";
const [prUrl, setPrUrl] = createSignal(initialUrl);
const [currentChat, setCurrentChat] = createSignal(CHAT);
let head = HEAD;
setWorkspace((d) => {
  d.ownedPullRequests = [
    { url: initialUrl, chatKey: `chat:${CHAT}`, policy: {} },
  ] as typeof d.ownedPullRequests;
});
const runs: Run[] = [];
const calls: { method: string; params: any }[] = [];
(rpc as any).call = async (method: string, params: any = {}) => {
  calls.push({ method, params: structuredClone(params) });
  if (method === "GetChangeRequest")
    return {
      url: params.url,
      number: params.url.endsWith("42") ? 42 : 99,
      title: params.url.endsWith("42")
        ? "Preserve payment context across retries"
        : "Unrelated change",
      body: "Retry timed-out payment requests without losing the original request context.",
      author: { login: "swaraj" },
      headRefName: "fix/payment-retries",
      baseRefName: "main",
      headRefOid: head,
      baseRefOid: "b".repeat(40),
      state: "OPEN",
      isDraft: false,
      reviewDecision: "",
      mergeable: "MERGEABLE",
      additions: 1,
      deletions: 1,
      comments: [],
      reviews: [],
      reviewThreads: posted ? [{ id: "t1", isResolved: false, isOutdated: false, path: "src/payments/retry.ts", line: 3, comments: [postedComment] }] : [],
      statusCheckRollup: [
        { name: "rust", context: "", status: "COMPLETED", conclusion: "SUCCESS", state: "", detailsUrl: "", targetUrl: "" },
        ...(posted ? [{ name: "", context: "Zuse Review", status: "", conclusion: "", state: "SUCCESS", detailsUrl: "", targetUrl: REVIEW_URL }] : []),
      ],
      files: [
        {
          path: "src/payments/retry.ts",
          additions: 1,
          deletions: 1,
          status: "modified",
        },
      ],
      autoMergeRequest: null,
      viewerLogin: "swaraj",
    };
  if (method === "GetChangeRequestDiff") return PATCH;

  if (method === "GetCodeReviewSetup")
    return {
      installed: !new URLSearchParams(location.search).has("missing"),
      version: "zuse-review 0.3.0 fixture",
      message: "Zuse Review isn't installed on this device yet.",
    };
  if (method === "ListCodeReviews")
    return params.targetDeviceId ? [] : structuredClone(runs);
  if (method === "ListAgentAccounts")
    return {
      accounts: [
        {
          id: "saved-codex",
          harness: "codex",
          email: "swaraj@example.test",
          authKind: "oauth",
          active: true,
          switchable: true,
        },
        {
          id: "saved-claude",
          harness: "claude-code",
          email: "review@example.test",
          authKind: "oauth",
          active: true,
          switchable: true,
        },
      ],
    };
  if (method === "StartCodeReview") {
    const old = runs.find((r) => r.id === params.requestId);
    if (old) return structuredClone(old);
    const { targetDeviceId, ...request } = params;
    const run: Run = {
      id: request.requestId,
      request,
      stage: "queued",
      createdAt: Date.now(),
      updatedAt: Date.now(),
      head: null,
      summary: null,
      findings: 0,
      error: null,
      activity: [],
      reviewUrl: null,
    };
    runs.unshift(run);
    const hold = new URLSearchParams(location.search).has("hold");
    STEPS.forEach((step, i) =>
      setTimeout(() => {
        if (run.stage === "cancelled") return;
        run.stage = i === 0 ? "fetching" : i < 5 ? "reviewing" : "verifying";
        run.activity = [...(run.activity ?? []), step].slice(-6);
        run.updatedAt = Date.now();
      }, 200 + i * 250),
    );
    if (!hold)
      setTimeout(() => {
        if (run.stage === "cancelled") return;
        Object.assign(run, { stage: "complete", head, findings: 1, summary: "Retries can double-charge customers. The rest of the change is fine.", activity: [], reviewUrl: REVIEW_URL, updatedAt: Date.now() });
        posted = true;
      }, 200 + STEPS.length * 250);
    return structuredClone(run);
  }
  const run = runs.find((r) => r.id === params.runId);
  if (method === "CancelCodeReview" && run) {
    Object.assign(run, { stage: "cancelled", activity: [], updatedAt: Date.now() });
  }
  if (method === "GetCodeReview" || method === "CancelCodeReview")
    return {
      run: structuredClone(run),
      report: run?.stage === "complete" ? { findings: [{ id: "finding-retry", candidate: { title: "Retry can charge the customer twice", severity: "high", location: { path: "src/payments/retry.ts", start_line: 2, end_line: 3 } } }] } : null,
    };
  return [];
};
Object.assign(window, {
  __reviews: {
    calls,
    setTheme,
    runs,
    reconnect: () => {
      setState((d) => {
        d.epoch++;
      });
      flush();
    },
    draft: () => draftFor(CHAT).text,
    focusAnotherChat: () => {
      setState((d) => {
        d.chats["unrelated-chat"] = {
          ...d.chats[CHAT]!,
          id: "unrelated-chat",
          title: "Another chat",
        };
      });
      setCurrentChat("unrelated-chat");
      flush();
    },
    openOther: () => {
      setPrUrl("https://github.com/acme/payments/pull/99");
      flush();
    },
    newHead: () => {
      head = "c".repeat(40);
    },
  },
});
const target = {
  get chatId() {
    return currentChat();
  },
  deviceId: device,
  targetDeviceId: null,
  cwd: "/repo",
  archived: false,
  space: null,
  git: true,
  local: true,
  branch: "fix/payment-retries",
  repoPath: "/repo",
};
render(
  () => (
    <div
      style={{
        display: "flex",
        height: "100vh",
        background: "var(--bg)",
        color: "var(--text)",
      }}
    >
      <aside
        style={{
          width: "190px",
          padding: "20px 14px",
          "border-right": "1px solid var(--border)",
          "font-size": "12px",
        }}
      >
        <strong>zuse</strong>
        <p style={{ "margin-top": "32px", color: "var(--text-muted)" }}>
          Chats
        </p>
        <p>Payment retry handling</p>
        <p style={{ "margin-top": "28px", color: "var(--text-muted)" }}>
          Pull requests
        </p>
      </aside>
      <main style={{ flex: 1, padding: "24px", "min-width": 0 }}>
        <strong>Payment retry handling</strong>
        <div
          style={{
            "margin-top": "48px",
            "font-size": "13px",
            "line-height": "1.8",
          }}
        >
          <p>
            Keep the original payment context when we retry after a timeout.
          </p>
          <p style={{ color: "var(--text-muted)" }}>
            The pull request is linked to this chat.
          </p>
        </div>
        <div
          style={{
            "margin-top": "40px",
            border: "1px solid var(--border)",
            "border-radius": "8px",
            padding: "12px",
            "font-size": "12px",
          }}
        >
          ↗ #42 Preserve payment context across retries
        </div>
        <textarea
          aria-label="Linked chat draft"
          readOnly
          value={draftFor(CHAT).text}
          placeholder="Follow up…"
          style={{
            width: "100%",
            "margin-top": "40px",
            height: "150px",
            background: "transparent",
            color: "var(--text)",
            border: "1px solid var(--border)",
            "border-radius": "8px",
            padding: "12px",
            font: "12px/1.5 var(--font-mono)",
          }}
        />
      </main>
      <section
        class="ws-surface"
        style={{
          width: "560px",
          "max-width": "100vw",
          "flex-shrink": 0,
          "border-left": "1px solid var(--border)",
        }}
      >
        <PullRequest target={target} url={prUrl()} active />
      </section>
    </div>
  ),
  document.getElementById("root")!,
);

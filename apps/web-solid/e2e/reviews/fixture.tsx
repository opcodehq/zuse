// UI-only fixture: real review page and sidebar navigation, simulated RPC, no GitHub/model writes.
import { render } from "@solidjs/web";
import { flush, createSignal } from "solid-js";
import { rpc } from "@/core/connection";
import { setState } from "@/core/store";
import { setView, view } from "@/core/view";
import { PullRequest } from "@/features/workspace/PullRequest";
import { setWorkspace } from "@/features/workspace/store";

import { draftFor } from "@/features/composer/drafts";
import type { Run, Report } from "@/features/reviews/model";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/shell/shell.css";
import "@/features/workspace/workspace.css";

const device = "review-runner";
const remote = "other-runner";
const theme = new URLSearchParams(location.search).get("theme") ?? "dark";
document.documentElement.dataset.theme = theme;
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
const candidate = {
  title: "Retry can charge the customer twice",
  severity: "high",
  location: {
    path: "src/payments/retry.ts",
    revision: "head" as const,
    start_line: 2,
    end_line: 2,
  },
  failure_scenario:
    "A timeout retries the payment with a new idempotency key. If the first request completed before the timeout, the retry creates a second charge.",
  impact: "Customers can be charged twice for the same order.",
  suggested_fix: "Reuse the original idempotency key across retries.",
  evidence: [
    {
      location: {
        path: "src/payments/retry.ts",
        revision: "head" as const,
        start_line: 2,
        end_line: 2,
      },
      excerpt: "  return sendPayment(request, randomUUID());",
    },
  ],
};
const report: Report = {
  summary:
    "The change moves payment retries into a shared helper. One verified finding remains in the idempotency contract between the caller and retry path.",
  status: "complete",
  snapshot: {
    head: "a".repeat(40),
    patch:
      "diff --git a/src/payments/retry.ts b/src/payments/retry.ts\n--- a/src/payments/retry.ts\n+++ b/src/payments/retry.ts\n@@ -1,3 +1,3 @@\n export function retry(request, originalKey) {\n-  return sendPayment(request, originalKey);\n+  return sendPayment(request, randomUUID());\n }\n",
    skipped: [],
  },
  findings: [{ id: "finding-retry", candidate }],
  warnings: ["Source excerpts checked. Reviewed code was not executed."],
  scorecard: {
    outcome: "findings_to_address",
    substantiated: 1,
    refuted: 1,
    unresolved: 0,
  },
  quality: {
    hypotheses: [
      {
        id: "hypothesis-1",
        candidate: { title: candidate.title },
        validation_error: null,
        assessment: {
          verdict: "substantiated",
          rationale: "The added random key breaks the caller’s retry contract.",
          reachability:
            "Payment timeout handler calls retry with the original request.",
          protection_checks:
            "The downstream provider deduplicates by key; it cannot deduplicate different keys.",
        },
      },
      {
        id: "hypothesis-2",
        candidate: { title: "Timeout could drop an error" },
        validation_error: null,
        assessment: {
          verdict: "refuted",
          rationale: "The caller already catches and records timeout errors.",
          reachability: "Inspected the caller and failure handler.",
          protection_checks: "Existing catch handler persists the failure.",
        },
      },
    ],
  },
};
const initialUrl = "https://github.com/acme/payments/pull/42";
const [prUrl, setPrUrl] = createSignal(initialUrl);
const [currentChat, setCurrentChat] = createSignal(CHAT);
let head = report.snapshot.head;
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
      reviewThreads: [],
      statusCheckRollup: [],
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
  if (method === "GetChangeRequestDiff") return report.snapshot.patch;

  if (method === "GetCodeReviewSetup")
    return {
      installed: !new URLSearchParams(location.search).has("missing"),
      version: "zuse-review 0.2.0 fixture",
      message: "Review runner installation required.",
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
      triage: {},
    };
    runs.unshift(run);
    setTimeout(() => {
      if (run.stage === "queued") {
        run.stage = "complete";
        run.head = report.snapshot.head;
        run.findings = 1;
        run.summary = report.summary;
        run.updatedAt = Date.now();
      }
    }, 500);
    return structuredClone(run);
  }
  const run = runs.find((r) => r.id === params.runId);
  if (method === "CancelCodeReview" && run) {
    run.stage = "cancelled";
    run.updatedAt = Date.now();
  }
  if (method === "TriageCodeReview" && run) {
    run.triage[params.findingId] = params.disposition;
    run.updatedAt = Date.now();
  }
  if (method === "DeleteCodeReview" && run) {
    runs.splice(runs.indexOf(run), 1);
    return { ok: true };
  }
  if (
    method === "GetCodeReview" ||
    method === "CancelCodeReview" ||
    method === "TriageCodeReview"
  )
    return {
      run: structuredClone(run),
      report: run?.stage === "complete" ? structuredClone(report) : null,
    };
  return [];
};
Object.assign(window, {
  __reviews: {
    calls,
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

// UI-only fixture: real review page and sidebar navigation, simulated RPC, no GitHub/model writes.
import { render } from "@solidjs/web";
import { flush, Show } from "solid-js";
import { rpc } from "@/core/connection";
import { setState } from "@/core/store";
import { setView, view } from "@/core/view";
import { Nav } from "@/features/sidebar";
import { ReviewsPage } from "@/features/reviews/Page";
import { draftFor } from "@/features/composer/drafts";
import type { Run, Report } from "@/features/reviews/model";
import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/shell/shell.css";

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
setView((d) => {
  d.route = {
    kind: "reviews",
    url: "https://github.com/acme/payments/pull/42",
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
const runs: Run[] = [];
const calls: { method: string; params: any }[] = [];
(rpc as any).call = async (method: string, params: any = {}) => {
  calls.push({ method, params: structuredClone(params) });
  if (method === "GetCodeReviewSetup")
    return { installed: !new URLSearchParams(location.search).has("missing"), version: "zuse-review 0.1.0 fixture",message:"Review runner installation required." };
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
    draft: () => draftFor("").text,
  },
});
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
        class="sb review-fixture-sidebar"
        style={{
          width: "205px",
          flex: "none",
          padding: "18px 10px",
          "border-right": "1px solid var(--border)",
        }}
      >
        <div style={{ padding: "12px", "font-weight": 600 }}>zuse</div>
        <Nav />
      </aside>
      <div style={{ flex: 1, "min-width": 0 }}>
        <Show
          when={view.route.kind === "reviews"}
          fallback={<p>Composer draft: {draftFor("").text}</p>}
        >
          <ReviewsPage />
        </Show>
      </div>
    </div>
  ),
  document.getElementById("root")!,
);

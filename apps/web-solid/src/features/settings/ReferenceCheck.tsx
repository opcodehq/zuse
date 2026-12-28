// Shown under a key field that holds 1Password references (crates/viewport/src/secret_reference.rs).
import { checkReferences, holdsReference, refuseReferences } from "@/core/secretReference";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { t } from "./i18n";
import "./reference-check.css";

type State = { kind: "idle" | "checking" | "found" } | { kind: "problem"; text: string };

/** What Zuse does with the references in `values`, and a check on `device`, which will read them. */
export function ReferenceCheck(props: { values: string[]; device?: string | null }) {
  const references = createMemo(() => props.values.filter(holdsReference).join("\n"));
  const [state, setState] = createSignal<State>({ kind: "idle" });
  let asked = 0;
  createEffect(() => [references(), props.device] as const, () => {
    asked++;
    setState({ kind: "idle" });
  });
  const check = async () => {
    const mine = ++asked;
    setState({ kind: "checking" });
    const problem = await checkReferences(references().split("\n"), props.device);
    if (mine !== asked) return;
    setState(problem ? { kind: "problem", text: problem.id ? t(problem.id, problem.text) : problem.text } : { kind: "found" });
  };
  const text = () => {
    const current = state();
    switch (current.kind) {
      case "idle": return t("secrets-reference_idle", "Read from 1Password when needed, never saved.");
      case "checking": return t("secrets-reference_checking", "Asking 1Password. Approve the request if it appears.");
      case "found": return t("secrets-reference_found", "Found in 1Password.");
      case "problem": return current.text;
    }
  };
  return (
    <Show when={references()}>
      <div class="reference-check">
        <span class="reference-check-text" role="status" data-state={state().kind}>{text()}</span>
        <Show when={state().kind !== "found"}>
          <button type="button" class="reference-check-button" disabled={state().kind === "checking"} onClick={() => void check()}>
            {t("secrets-reference_check", "Check")}
          </button>
        </Show>
      </div>
    </Show>
  );
}

/** Why the references in `values` can't be saved on `device`, in the person's language. */
export function referenceRefusal(values: string[], device?: string | null): string | null {
  const refused = refuseReferences(values, device);
  return refused && t(refused.id, refused.text);
}

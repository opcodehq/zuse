// The speech model on the connected computer: get it, follow the download, try again or remove it.
import { t } from "@/features/settings/i18n";
import { type JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { change, changeError, problemText, size, type Offered } from "./sources";

/** What stands in the way, if anything does. */
export const problem = (model: Offered | undefined) =>
  changeError() ?? (model?.readiness.state === "failed" ? problemText(model.readiness.problem) : null);

export const loading = (model: Offered | undefined) => model?.readiness.state === "downloading" || model?.readiness.state === "checking";

/** How far a download is, 0 to 1, or null when nobody knows. */
export function fraction({ readiness, size: total }: Offered): number | null {
  if (readiness.state === "checking") return 1;
  return readiness.state === "downloading" && readiness.received !== undefined && total ? readiness.received / total : null;
}

export function progressText({ readiness, size: total }: Offered): string {
  if (readiness.state === "checking") return t("native-dictation_checking", "Checking the download…");
  if (readiness.state === "downloading" && readiness.received !== undefined && total) return t("native-dictation_progress", "{ $received } of { $total }", { received: size(readiness.received), total: size(total) });
  return t("native-dictation_downloading_note", "This can take a few minutes.");
}

export function Progress(props: { model: Offered }) {
  return (
    <div class="dct-progress">
      <span>{progressText(props.model)}</span>
      <Show when={fraction(props.model) !== null}>
        <div class="dct-bar" role="progressbar" aria-label={t("native-dictation_downloading", "Downloading the speech model")} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(fraction(props.model)! * 100)}>
          <span style={{ width: `${fraction(props.model)! * 100}%` }} />
        </div>
      </Show>
    </div>
  );
}

interface Action { label: string; run: "download" | "cancel" | "remove"; commit?: boolean }

/** The one thing to do about the model now. The system keeps its own, so there is nothing to remove. */
export function ModelAction(props: { model: Offered; children: (action: () => Action, run: () => void) => JSX.Element }) {
  const action = (): Action | null => {
    const { readiness, size: total } = props.model;
    switch (readiness.state) {
      case "needs-download":
        return { label: total ? t("native-dictation_download", "Download { $size }", { size: size(total) }) : t("native-dictation_download_system", "Download"), run: "download", commit: true };
      case "failed":
        return { label: t("common-startup_surface_try_again", "Try again"), run: "download", commit: true };
      case "ready":
        return total ? { label: t("common-remove", "Remove"), run: "remove" } : null;
      default:
        return { label: t("common-cancel", "Cancel"), run: "cancel" };
    }
  };
  const run = () => {
    const current = action();
    if (current) change(props.model.source, current.run);
  };
  return <Show when={action()}>{current => props.children(current, run)}</Show>;
}

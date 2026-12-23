// A pasted Linear or Jira issue link, or a key on its own, attaches the issue itself.
import { rpc } from "@/core/connection";
import { cloudTarget } from "./cloud";
import { targetDeviceId } from "./catalog";
import { attachmentsFor } from "./drafts";
import { mayNameIssue } from "./issue-reference";
import { stageFiles } from "./send";

/** The text stays where it was pasted. When no connected tracker knows the issue, nothing else happens. */
export function attachIssue(text: string, draft: string) {
  if (!mayNameIssue(text) || cloudTarget()) return;
  void rpc.call<{ fileName: string; text: string }>("automation.issue", { text: text.trim(), targetDeviceId: targetDeviceId() }).then(issue => {
    if (!attachmentsFor(draft).some(file => file.name === issue.fileName)) stageFiles([new File([issue.text], issue.fileName, { type: "text/markdown" })], draft);
  }, () => {});
}

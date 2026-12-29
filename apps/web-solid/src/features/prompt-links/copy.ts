// "Copy prompt link": the draft in the message box, or a message you sent, as a link that opens it again.
import { view } from "@/core/view";
import { cloudProject } from "@/features/composer/cloud";
import { draftSpace, resolve, selectedChat } from "@/features/composer/catalog";
import { cloudTarget } from "@/features/composer/cloudCatalog";
import { attachmentsFor, draftFor } from "@/features/composer/drafts";
import { loadLink, type LinkModule } from "@/features/connection/link/wasm";
import { state } from "@/core/store";
import { writeClipboard } from "@/ui/clipboard";
import { toast } from "@/ui/primitives";

const draftKey = () => view.selectedChatId ?? "";
/** Whether the message box holds text a link could carry. */
export const linkableDraft = () => !!draftFor(draftKey()).text.trim();

let module: LinkModule | null = null;
/** Loads the link module ahead of the click that copies. */
export function preparePromptLinks() {
  void loadLink().then(loaded => { module = loaded; }, () => {});
}

export async function copyPromptLink(text: string, more = false, run?: { repository?: string; agent?: string; model?: string }) {
  let url: string;
  try {
    module ??= await loadLink();
    url = module.promptLinkUrl(text, run?.repository, run?.agent, run?.model);
  } catch (error) {
    const reason = error instanceof Error ? error.message : "";
    toast(reason === "tooLong" ? "This prompt is over 8,000 characters, too long for a link."
      : reason === "noPrompt" || reason === "onlyHidden" ? "There is no text to put in a link." : "Couldn't make a prompt link. Try again.", "danger");
    return;
  }
  if (!(await writeClipboard(url))) toast("Couldn't copy to the clipboard.", "danger");
  else toast(more ? "Prompt link copied. Attached files and notes aren't part of it." : "Prompt link copied");
}

/** The draft in front; `run` adds its project, agent and model. */
export function copyDraftLink(run: boolean) {
  const key = draftKey();
  const draft = draftFor(key);
  const more = attachmentsFor(key).length > 0 || !!draft.annotations?.length;
  if (!run) return copyPromptLink(draft.text, more);
  const chat = selectedChat();
  const space = chat?.spaceId ? state.spaces[chat.spaceId] : draftSpace();
  const picked = resolve();
  return copyPromptLink(draft.text, more, {
    repository: (cloudTarget() ? cloudProject()?.repositoryUrl as string | undefined : space?.remoteRepository) ?? undefined,
    agent: picked.harness,
    model: picked.modelId,
  });
}

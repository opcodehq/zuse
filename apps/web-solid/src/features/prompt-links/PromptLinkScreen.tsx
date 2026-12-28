// What a prompt link shows before anything happens: the whole prompt, over the app or the sign-in page.
import { hostedBrowser } from "@/core/auth";
import { harnessIcon, harnessTint } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { Button, Dialog } from "@/ui/primitives";
import { type JSX } from "@solidjs/web";
import { Show } from "solid-js";
import type { PromptLink } from "@/features/connection/link/wasm";
import { acceptPromptLink, appLink, arrival, dismissPromptLink, placePromptLink, type Arrival } from "./arrival";
import { linkedRunName } from "./name";
import "./prompt-links.css";

const ERRORS: Record<Extract<Arrival, { kind: "failed" }>["error"], string> = {
  noPrompt: "This link has no prompt in it.",
  tooLong: "This link's prompt is over 8,000 characters, so it wasn't opened.",
  onlyHidden: "This link's prompt has no visible text, so it wasn't opened.",
  unreadableRepository: "This link names a repository Zuse can't read, so it wasn't opened.",
  unavailable: "Couldn't read this link. Reload the page to try again.",
};

function Prompt(props: { link: PromptLink }) {
  const run = () => props.link.agent || props.link.model;
  return (
    <>
      <Show when={props.link.hiddenCharacters}>
        <p class="pl-warning"><Icon name="danger-triangle" size={14} />{props.link.hiddenCharacters === 1 ? "1 invisible character was removed." : `${props.link.hiddenCharacters} invisible characters were removed.`}</p>
      </Show>
      <div class="pl-prompt" tabindex={0} role="region" aria-label="Prompt">{props.link.prompt}</div>
      <Show when={props.link.repository || run()}>
        <div class="pl-details">
          <Show when={props.link.repository}>{repository => <span><Icon name="folder" size={14} /><b title={repository().name}>{repository().name}</b></span>}</Show>
          <Show when={run()}>
            <span><Icon name={harnessIcon(props.link.agent, "bot")} size={14} style={{ color: harnessTint(props.link.agent) }} /><b title={props.link.model ?? undefined}>{linkedRunName(props.link.agent, props.link.model)}</b></span>
          </Show>
        </div>
      </Show>
    </>
  );
}

export function PromptLinkScreen(): JSX.Element {
  const now = <K extends Arrival["kind"]>(kind: K) => { const value = arrival(); return value?.kind === kind ? value as Extract<Arrival, { kind: K }> : null; };
  const close = (open: boolean) => { if (!open) dismissPromptLink(); };
  return (
    <>
      <Dialog class="pl-dialog" open={!!now("shown")} onOpenChange={close} title="Open this prompt in Zuse" description="It came from a link. Nothing is sent until you send it."
        footer={<>
          <Show when={hostedBrowser()}><a class="pl-get" href="https://www.zuse.sh/download" target="_blank" rel="noopener noreferrer">Get Zuse</a></Show>
          <a class="btn" data-variant="outline" href={appLink()}>Open in the app</a>
          <Button variant="primary" onClick={acceptPromptLink}>Continue in browser</Button>
        </>}>
        <Show when={now("shown")}>{value => <Prompt link={value().link} />}</Show>
      </Dialog>
      <Dialog class="pl-dialog" open={!!now("conflict")} onOpenChange={close} title="You have an unsent draft" description="Add the prompt from this link below it, or replace its text."
        footer={<>
          <Button variant="ghost" onClick={dismissPromptLink}>Cancel</Button>
          <Button variant="outline" onClick={() => placePromptLink(true)}>Replace text</Button>
          <Button variant="primary" onClick={() => placePromptLink()}>Add to draft</Button>
        </>}>
        <Show when={now("conflict")}>{value => <Prompt link={value().link} />}</Show>
      </Dialog>
      <Dialog open={!!now("failed")} onOpenChange={close} title="Couldn't open this link" description={ERRORS[now("failed")?.error ?? "unavailable"]}
        footer={<Button variant="primary" onClick={dismissPromptLink}>OK</Button>} />
    </>
  );
}

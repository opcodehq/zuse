// Inviting people by email: addresses become chips, then each one says what happened. Used in onboarding and Settings.
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { For, Show } from "solid-js";
import { absorbEmails, validEmail } from "./model";
import { removeChip, team, typeInvite, type InviteOutcome } from "./state";
import "@/features/plugins-cloud/cloud/onboarding.css";

/** Every address that would be sent, counting the one still being typed once it looks complete. */
export const inviteReady = (typed: string) => absorbEmails(team.chips, typed, true).chips;

export function InviteComposer(props: { typed: string; onTyped: (text: string) => void; onSubmit: () => void }) {
  let field: HTMLInputElement | undefined;
  const invalid = () => team.chips.filter(chip => !validEmail(chip));
  const hint = () => {
    const bad = invalid();
    if (bad.length === 1) return `${bad[0]} isn't an email address. Remove it to send.`;
    if (bad.length) return `${bad.length} of these aren't email addresses. Remove them to send.`;
    return "Separate addresses with commas or paste a list. People join as Members; you can change roles once they're in.";
  };
  return (
    <>
      <div class="ob-invite" onMouseDown={event => { if (event.target === event.currentTarget) { event.preventDefault(); field?.focus(); } }}>
        <For each={team.chips}>
          {email => (
            <span class="ob-email" data-invalid={validEmail(email) ? undefined : "true"}>
              <span>{email}</span>
              <button type="button" aria-label={`Remove ${email}`} onClick={() => removeChip(email)}><Icon name="close" size={10} /></button>
            </span>
          )}
        </For>
        <input
          ref={field}
          type="email"
          multiple
          aria-label="Email addresses"
          placeholder={team.chips.length ? "" : "name@company.com"}
          autocomplete="off"
          value={props.typed}
          onInput={event => props.onTyped(typeInvite(event.currentTarget.value))}
          onPaste={event => {
            const text = event.clipboardData?.getData("text") ?? "";
            if (!/[,;\s]/.test(text.trim())) return;
            event.preventDefault();
            props.onTyped(typeInvite(`${props.typed}${text}`, true));
          }}
          onKeyDown={event => {
            if (event.key === "Enter") { event.preventDefault(); props.onSubmit(); }
            else if (event.key === "Backspace" && !props.typed && team.chips.length) removeChip(team.chips.at(-1)!);
          }}
        />
      </div>
      <p class={invalid().length ? "ob-error" : "ob-note"}>{hint()}</p>
    </>
  );
}

const outcome = (row: InviteOutcome) => row.state === "sent" ? "Invitation sent" : row.state === "already-invited" ? "Already invited. They can still use their earlier email." : row.state === "already-member" ? "Already a member of this workspace" : row.message ?? "Couldn't send. Try again.";

export function InviteResults() {
  return (
    <Show when={team.results.length || team.busy === "invite"}>
      <div class="ob-list" role="status">
        <For each={team.results}>
          {row => (
            <div class="ob-row">
              <span class="ob-row-text"><span class="ob-row-title">{row.email}</span><span class={row.state === "failed" ? "ob-error" : "ob-row-sub"}>{outcome(row)}</span></span>
              <Icon name={row.state === "sent" ? "check" : row.state === "failed" ? "danger-triangle" : "info-circle"} size={14} class={row.state === "sent" ? "ob-ok" : row.state === "failed" ? "ob-error-icon" : undefined} />
            </div>
          )}
        </For>
        <Show when={team.busy === "invite" && team.target}>
          <div class="ob-row"><span class="ob-row-text"><span class="ob-row-title">{team.target}</span><span class="ob-row-sub">Sending…</span></span><GlyphSpinner box={13} cell={1.5} decorative /></div>
        </Show>
      </div>
    </Show>
  );
}

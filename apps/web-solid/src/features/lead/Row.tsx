// The lead's row, first in the sidebar (crates/ui/src/shell/lead.rs).
import { createMemo, Show } from "solid-js";
import { leadEnabled } from "@/core/experiments";
import { state } from "@/core/store";
import { now } from "@/features/sidebar/util";
import { Avatar } from "@/features/interns/Avatar";
import { hostedInterns } from "@/features/interns/cloud";
import { waitingCases } from "./model";
import { LEAD_FACE, leadIntern, leadMood, leadOffered, leadShown, openLead } from "./state";
import "./lead.css";

export function LeadRow() {
  const intern = createMemo(leadIntern);
  const waiting = () => waitingCases(intern()?.lead).length;
  const mood = createMemo(() => leadMood(intern(), now()));
  return (
    <Show when={leadEnabled() && !hostedInterns() && leadOffered() && state.internsReady}>
      <button type="button" class="lead-row" aria-current={leadShown() ? "page" : undefined} aria-label={waiting() ? `Lead, ${waiting()} to answer` : "Lead"} onClick={openLead}>
        <Avatar avatar={intern()?.config.avatar ?? LEAD_FACE} size={24} mood={mood()} />
        <span class="lead-row-name">Lead</span>
        <Show when={waiting()}><span class="lead-count">{waiting()}</span></Show>
      </button>
    </Show>
  );
}

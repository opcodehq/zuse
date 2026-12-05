import { openCloud } from "@/features/plugins-cloud";
import { workspace } from "@/features/workspace/store";
import { Show } from "solid-js";
import { openCloudWorkspace } from "@/features/connection/cloud";
import { archiveWorkspace } from "@/features/plugins-cloud/cloud/state";
import { Icon } from "@/ui/Icon";
import { toast } from "@/ui/primitives";
import { changeAttention, openSnoozeDialog } from "./attention";
import { ActivityRowActions } from "./ActivityRowActions";
import type { CloudActivityEntry } from "./cloud-activity";
import { dropHandlers, endDrag, startDrag } from "./drag";
import { EntriesMenu } from "./menus";
import { setPinned } from "./pins";
import { ProjectAvatar, StatusMark } from "./Row";
import { harnessIcon, harnessTint, now, timeAgo } from "./util";

export function CloudActivityRow(props: { entry: CloudActivityEntry; height: number }) {
  const pr = () => workspace.ownedPullRequests.find(pr => pr.workspaceId === props.entry.workspaceId);
  const target = () => ({ kind: "cloudWorkspace" as const, workspaceId: props.entry.workspaceId });
  const compact = () => props.entry.shelf === "snoozed" || props.entry.shelf === "settled";
  return <div class="sb-row" data-two-line={!compact() ? "true" : undefined} data-shelf={props.entry.shelf} data-chat-id={props.entry.id} style={{ height: `${props.height}px` }} draggable={props.entry.pendingLaunch ? "false" : "true"} onDragStart={event => startDrag(event, props.entry.id)} onDragEnd={endDrag} {...dropHandlers(() => ({ kind: "row", chatId: props.entry.id, zone: props.entry.shelf === "pinned" ? { kind: "pinned" } : { kind: "shelf", shelf: props.entry.shelf } }))}>
    <button type="button" class="sb-row-open sb-focus" aria-label={`${props.entry.title}, cloud chat`} onClick={() => {
      if (props.entry.pendingLaunch) { openCloud("chats"); return; }
      try { openCloudWorkspace({ workspaceId: props.entry.workspaceId, ...props.entry.owner }); }
      catch (error) { toast(error instanceof Error ? error.message : "Could not open cloud chat", "danger"); }
    }}><ProjectAvatar name={props.entry.project} remotes={[props.entry.repository]} /><span class="sb-row-body"><span class="sb-row-line"><Show when={props.entry.shelf === "pinned"}><span class="sb-pin-mark" role="img" aria-label="Pinned"><Icon name="pin" size={11} /></span></Show><span class="sb-row-title">{props.entry.title}</span></span><Show when={!compact()}><span class="sb-row-meta"><span class="sb-row-loc">{props.entry.project}<Show when={props.entry.branch}> · {props.entry.branch}</Show></span><Icon name="dither-cloud" size={11} /><Show when={props.entry.provider}>{provider => <span title={provider()} style={{ display: "inline-flex", color: harnessTint(provider()) ?? undefined }}><Icon name={harnessIcon(provider())} size={11} /></span>}</Show><Show when={pr()}>{pr => <span title={`${pr().state} pull request`}>#{pr().number}</span>}</Show></span></Show></span></button>
    <span class="sb-row-trail"><Show when={props.entry.status !== "idle"}><StatusMark chatId={props.entry.id} status={props.entry.status} /></Show><span class="sb-row-time" title={props.entry.until ? new Date(props.entry.until).toLocaleString() : undefined}>{props.entry.until ? new Date(props.entry.until).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : props.entry.at ? timeAgo(props.entry.at, now()) : ""}</span>
      <Show when={!props.entry.pendingLaunch}><ActivityRowActions quiet={compact()} onAttention={request => void changeAttention(target(), request)} onCustomSnooze={() => openSnoozeDialog(target())} more={<EntriesMenu label="More actions" entries={() => [
        { kind: "item", label: props.entry.shelf === "pinned" ? "Unpin" : "Pin", icon: "pin", onSelect: () => setPinned(props.entry.id, props.entry.shelf !== "pinned") },
        { kind: "item", label: "Archive", icon: "archive-minimalistic", disabled: !!props.entry.owner.organizationId, onSelect: () => archiveWorkspace(props.entry.workspaceId) },
      ]} trigger={attrs => <button {...attrs} type="button" aria-label="More actions"><Icon name="more-horizontal" size={13} /></button>} />} /></Show>
    </span>
  </div>;
}

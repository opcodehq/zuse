import { ActivityRowContent } from "./ActivityRowContent";
import { openCloud } from "@/features/plugins-cloud";
import { linkedPrCounts, workspace } from "@/features/workspace/store";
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
import { DiffStat, ProjectAvatar, StatusMark } from "./Row";
import { harnessIcon, harnessTint, now, timeAgo } from "./util";

export function CloudActivityRow(props: { entry: CloudActivityEntry; height: number }) {
  const pr = () => workspace.ownedPullRequests.find(pr => pr.workspaceId === props.entry.workspaceId);
  const diff = () => linkedPrCounts(workspace.ownedPullRequests.filter(pr => pr.workspaceId === props.entry.workspaceId));
  const target = () => ({ kind: "cloudWorkspace" as const, workspaceId: props.entry.workspaceId });
  const compact = () => props.entry.shelf === "snoozed" || props.entry.shelf === "settled";
  return <div class="sb-row sb-activity-row" data-two-line={!compact() ? "true" : undefined} data-shelf={props.entry.shelf} data-chat-id={props.entry.id} style={{ height: `${props.height}px` }} draggable={props.entry.pendingLaunch ? "false" : "true"} onDragStart={event => startDrag(event, props.entry.id)} onDragEnd={endDrag} {...dropHandlers(() => ({ kind: "row", chatId: props.entry.id, zone: props.entry.shelf === "pinned" ? { kind: "pinned" } : { kind: "shelf", shelf: props.entry.shelf } }))}>
    <ActivityRowContent title={props.entry.title} pinned={props.entry.shelf === "pinned"}
      metadata={<><ProjectAvatar name={props.entry.project} remotes={[props.entry.repository]} /><span class="sb-activity-project">{props.entry.project}</span><Show when={props.entry.branch}><span class="sb-activity-branch">{props.entry.branch}</span></Show><span class="sb-activity-marks"><Show when={diff()}>{d => <DiffStat additions={d().additions} deletions={d().deletions} />}</Show><Show when={pr()}>{pr => <span>#{pr().number}</span>}</Show><Show when={props.entry.provider}>{provider => <span title={provider()} style={{ color: harnessTint(provider()) ?? undefined }}><Icon name={harnessIcon(provider())} size={12} /></span>}</Show><Icon name="dither-cloud" size={12} /></span></>}
      age={props.entry.until ? new Date(props.entry.until).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : props.entry.at ? timeAgo(props.entry.at, now()) : ""}
      ageTitle={props.entry.until ? new Date(props.entry.until).toLocaleString() : undefined}
      status={props.entry.status !== "idle" ? <StatusMark chatId={props.entry.id} status={props.entry.status} /> : undefined}
      button={{ "aria-label": `${props.entry.title}, cloud chat`, onClick: () => {
        if (props.entry.pendingLaunch) { openCloud("chats"); return; }
        try { openCloudWorkspace({ workspaceId: props.entry.workspaceId, ...props.entry.owner }); }
        catch (error) { toast(error instanceof Error ? error.message : "Could not open cloud chat", "danger"); }
      } }}
      actions={!props.entry.pendingLaunch ? <ActivityRowActions quiet={compact()} onAttention={request => void changeAttention(target(), request)} onCustomSnooze={() => openSnoozeDialog(target())} more={<EntriesMenu label="More actions" entries={() => [
        { kind: "item", label: props.entry.shelf === "pinned" ? "Unpin" : "Pin", icon: "pin", onSelect: () => setPinned(props.entry.id, props.entry.shelf !== "pinned") },
        { kind: "item", label: "Archive", icon: "archive-minimalistic", disabled: !!props.entry.owner.organizationId, onSelect: () => archiveWorkspace(props.entry.workspaceId) },
      ]} trigger={attrs => <button {...attrs} type="button" aria-label="More actions"><Icon name="more-horizontal" size={13} /></button>} />} /> : undefined}
    />
  </div>;
}

// The workspace's audit log, opened from Settings → Workspace → Security (owners and admins).
import { Action, ErrorStrip, PageTitle, Row } from "@/features/plugins-cloud/ui";
import { Icon } from "@/ui/Icon";
import { createSignal, For, Show } from "solid-js";
import { audit, exportAudit, filterAudit, loadAudit } from "./audit-state";
import { memberName } from "./changes";
import { Avatar, Blank, Choice } from "./parts";
import { auditActor, auditOrigin, RANGES, type AuditEntry } from "./security-model";
import { team } from "./state";
import "./workspace.css";

const TIME = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const EXACT = new Intl.DateTimeFormat(undefined, { dateStyle: "long", timeStyle: "long" });

export function AuditLog(props: { onBack: () => void }) {
  const [saved, setSaved] = createSignal(false);
  // Not during the render: loading writes to the store this page reads.
  queueMicrotask(() => void loadAudit());
  const people = () => [{ value: "", label: "Everyone" }, ...(team.team?.members ?? []).map(row => ({ value: row.userId ?? "", label: memberName(row) })).filter(row => row.value)];
  const groups = () => [{ value: "", label: "All activity" }, ...audit.groups.map(row => ({ value: row.id, label: row.label }))];
  const filtered = () => !!(audit.filter.actor || audit.filter.action || audit.filter.days);
  const save = async () => { if (await exportAudit()) { setSaved(true); setTimeout(() => setSaved(false), 2500); } };
  return (
    <div class="pc-page">
      <nav class="pc-crumbs" aria-label="Breadcrumb">
        <button type="button" class="pc-crumb" aria-label="Back to workspace settings" onClick={() => props.onBack()}><Icon name="alt-arrow-left" size={14} />Workspace</button>
        <span aria-hidden="true">/</span>
        <span aria-current="page">Audit log</span>
      </nav>
      <PageTitle title="Audit log" subtitle={`Who signed in and what they changed. Entries are kept for ${audit.retentionDays} days.`} />
      <div class="pc-stack">
        <Show when={audit.error}>{error => <ErrorStrip>{error()} <button type="button" class="pc-link-button" onClick={() => void loadAudit()}>Try again</button></ErrorStrip>}</Show>
        <div class="ws-audit-filters">
          <Choice label="Person" value={audit.filter.actor} items={people()} onChange={actor => void filterAudit({ actor })} />
          <Choice label="Activity" value={audit.filter.action} items={groups()} onChange={action => void filterAudit({ action })} />
          <Choice label="Time" value={String(audit.filter.days)} items={RANGES.map(row => ({ value: String(row.days), label: row.label }))} onChange={days => void filterAudit({ days: Number(days) })} />
          <Action busy={audit.exporting} disabled={!audit.entries.length} onClick={() => void save()}>{saved() ? "Exported" : "Export CSV"}</Action>
        </div>
        <div class="pc-card" aria-busy={audit.loading ? "true" : "false"}>
          <For each={audit.entries} keyed={row => row.id}>{row => <Entry entry={row()} />}</For>
          <Show when={!audit.entries.length && !audit.error}>
            <Show when={audit.loaded && !audit.loading} fallback={<Blank title="Loading the audit log" body="Reading the latest entries…" />}>
              <Blank title={filtered() ? "Nothing matches" : "Nothing recorded yet"} body={filtered() ? "Choose other filters to see more." : "Sign-ins and changes to this workspace show up here."} />
            </Show>
          </Show>
          <Show when={audit.next}><div class="pc-row-tail ws-more"><Action busy={audit.loading} onClick={() => void loadAudit(true)}>Load older</Action></div></Show>
        </div>
      </div>
    </div>
  );
}

function Entry(props: { entry: AuditEntry }) {
  const name = () => auditActor(props.entry);
  return (
    <Row
      title={<span class="ws-person"><Avatar seed={props.entry.actorId || "system"} name={name()} shape="person" /><span class="ws-person-copy"><span class="ws-person-name"><span>{name()}</span></span><small>{props.entry.summary}</small></span></span>}
      action={
        <span class="ws-audit-when">
          <time datetime={new Date(props.entry.createdAt).toISOString()} title={EXACT.format(props.entry.createdAt)}>{TIME.format(props.entry.createdAt)}</time>
          <small title={props.entry.client ?? undefined}>{auditOrigin(props.entry)}</small>
        </span>
      }
    />
  );
}

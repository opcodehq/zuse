// The sidebar's Interns, like crates/ui/src/shell/interns.rs: a face, a name, and a line under it only when there is news.
// Their threads live in each Intern's panel, not here.
import "./interns.css";
import { ContextMenu } from "@kobalte/core/context-menu";
import { createMemo, createSignal, For, Show } from "solid-js";
import { state } from "@/core/store";
import { view } from "@/core/view";
import type { Intern } from "@/core/intern-types";
import { now } from "@/features/sidebar/util";
import { Icon } from "@/ui/Icon";
import type { MenuItem } from "@/ui/primitives";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { cloudInterns, hostedInterns, openCloudIntern } from "./cloud";
import { cloudMood, computerLabel, needsCount, type CloudIntern } from "./cloud-model";
import type { Mood } from "./mascot-motion";
import { RemoveIntern, type Removal } from "./RemoveIntern";
import { rowNote } from "./row-note";
import { newInternOpen, openIntern, openInternSettings, openNewIntern, selectedIntern } from "./state";
import { WorkerDialog } from "./Threads";

function Row(props: { intern: Intern; mood: Mood; note: string | null; selected: boolean; onOpen: () => void; items: MenuItem[] }) {
  const name = () => props.intern.config.name;
  return (
    <ContextMenu modal={false}>
      <ContextMenu.Trigger as={(attrs: Record<string, unknown>) => (
        <button {...attrs} type="button" class="zp-row" data-intern-id={props.intern.id} aria-current={props.selected ? "page" : undefined}
          aria-label={`Open Intern ${name()}${props.note ? `, ${props.note}` : ""}`} onClick={() => props.onOpen()}>
          <Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={36} mood={props.mood} />
          <span class="zp-row-lines">
            <span class="zp-row-name">{name()}</span>
            <Show when={props.note}><span class="zp-row-note">{props.note}</span></Show>
          </span>
          <Show when={needsCount(props.intern)}><span class="zp-row-dot" /></Show>
        </button>
      )} />
      <ContextMenu.Portal>
        <ContextMenu.Content class="menu" aria-label={`Actions for ${name()}`}>
          <For each={props.items}>
            {item => item.separator ? <ContextMenu.Separator class="menu-sep" /> : (
              <ContextMenu.Item class="menu-item" data-danger={item.danger ? "true" : undefined} onSelect={() => item.onSelect?.()}>
                <Icon name={item.icon!} size={14} />{item.label}
              </ContextMenu.Item>
            )}
          </For>
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu>
  );
}

export function InternSidebar() {
  const hosted = hostedInterns();
  const [removing, setRemoving] = createSignal<{ intern: Intern; kind: Removal } | null>(null);
  const [starting, setStarting] = createSignal<Intern | null>(null);
  const interns = createMemo(() => state.interns.filter(z => z.status !== "archived" && !z.lead)
    .sort((a, b) => a.config.name.toLowerCase().localeCompare(b.config.name.toLowerCase()) || a.id.localeCompare(b.id)));
  const cloud = createMemo(() => (hosted ? cloudInterns.rows.filter(row => row.intern.status !== "archived") : []));
  const cloudNote = (row: CloudIntern) =>
    row.status === "starting" || row.status === "failed" ? computerLabel(row.status) : rowNote(row.intern, cloudMood(row));
  const remove = (intern: Intern): MenuItem => ({ label: "Delete…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => setRemoving({ intern, kind: "delete" }) });
  return (
    <Show when={state.internsSupported !== false}>
      <section class="zp-sidebar" aria-labelledby="zp-sidebar-label">
        <div class="sb-heading">
          <span class="sb-heading-label" id="zp-sidebar-label">Interns</span>
          <button type="button" class="sb-hbtn" aria-label="New Intern" title="New Intern" data-active={newInternOpen() ? "true" : undefined} onClick={openNewIntern}>
            <Icon name="plus" size={14} />
          </button>
        </div>
        <div class="zp-rows">
          <For each={interns()} keyed={intern => intern.id}>
            {intern => {
              const mood = createMemo(() => moodOf(intern(), now()));
              return <Row intern={intern()} mood={mood()} note={rowNote(intern(), mood())} selected={selectedIntern()?.id === intern().id} onOpen={() => openIntern(intern())}
                items={[
                  { label: "New thread", icon: "plus", onSelect: () => setStarting(intern()) },
                  { label: "Settings", icon: "settings", onSelect: () => openInternSettings(intern()) },
                  { label: "Archive with threads", icon: "archive-minimalistic", onSelect: () => setRemoving({ intern: intern(), kind: "archive" }) },
                  { label: "", separator: true },
                  remove(intern()),
                ]} />;
            }}
          </For>
          <For each={cloud()} keyed={row => row.intern.id}>
            {row => <Row intern={row().intern} mood={cloudMood(row())} note={cloudNote(row())} selected={view.route.kind === "interns" && view.route.internId === row().intern.id}
              onOpen={() => openCloudIntern(row().intern.id)} items={[remove(row().intern)]} />}
          </For>
        </div>
        <Show when={state.internsError ?? (cloud().length ? null : cloudInterns.error)}>{error => <p class="zp-error zp-rows-error">Interns unavailable: {error()}</p>}</Show>
        <Show when={removing()}>{target => <RemoveIntern intern={target().intern} kind={target().kind} onClose={() => setRemoving(null)} />}</Show>
        <Show when={starting()}>{intern => <WorkerDialog intern={intern()} mode="delegate" close={() => setStarting(null)} />}</Show>
      </section>
    </Show>
  );
}

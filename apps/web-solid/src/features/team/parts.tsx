// Small pieces of Settings → Workspace (crates/viewport/src/workspace_team/style.rs).
import { Icon } from "@/ui/Icon";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { For, Show } from "solid-js";
import { assignableRoles, hue, initials, roleDescription } from "./changes";
import { roleLabel } from "./model";
import "./workspace.css";

/** A monogram: rounded square for a workspace, circle for a person, dashed while they haven't joined. */
export function Avatar(props: { seed: string; name: string; shape?: "workspace" | "person" | "invited"; large?: boolean }) {
  return (
    <span class="ws-avatar" data-shape={props.shape ?? "workspace"} data-large={props.large ? "true" : undefined} style={{ "--ws-hue": String(hue(props.seed)) }} aria-hidden="true">
      {props.shape === "invited" ? (props.name[0] ?? "?").toUpperCase() : initials(props.name)}
    </span>
  );
}

/** One member's role, with removal at the end so each row keeps a single control. */
export function RoleMenu(props: { name: string; role: string; actor: string | null; disabled?: boolean; onRole: (role: string) => void; onRemove: () => void }) {
  return (
    <DropdownMenu placement="bottom-end" gutter={4} modal={false}>
      <DropdownMenu.Trigger class="ws-picker" aria-label={`Role of ${props.name}: ${roleLabel(props.role)}`} disabled={props.disabled}>
        <span>{roleLabel(props.role)}</span><Icon name="alt-arrow-down" size={12} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu ws-role-menu">
          <For each={assignableRoles(props.actor)}>
            {role => (
              <DropdownMenu.Item class="menu-item ws-role" onSelect={() => { if (role !== props.role) props.onRole(role); }}>
                <span class="ws-role-copy"><span>{roleLabel(role)}</span><small>{roleDescription(role)}</small></span>
                <Show when={role === props.role}><Icon name="check" size={13} /></Show>
              </DropdownMenu.Item>
            )}
          </For>
          <DropdownMenu.Separator class="menu-sep" />
          <DropdownMenu.Item class="menu-item" data-danger="true" onSelect={() => props.onRemove()}><Icon name="trash-bin-minimalistic" size={14} />Remove from workspace</DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

/** A small select: the value on its button, the choices in a menu. */
export function Choice(props: { label: string; value: string; items: { value: string; label: string }[]; onChange: (value: string) => void; disabled?: boolean }) {
  const current = () => props.items.find(item => item.value === props.value)?.label ?? props.items[0]?.label ?? "";
  return (
    <DropdownMenu placement="bottom-start" gutter={4} modal={false}>
      <DropdownMenu.Trigger class="ws-picker" aria-label={`${props.label}: ${current()}`} disabled={props.disabled}>
        <span>{current()}</span><Icon name="alt-arrow-down" size={12} />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu ws-choice-menu">
          <For each={props.items}>
            {item => (
              <DropdownMenu.Item class="menu-item" onSelect={() => { if (item.value !== props.value) props.onChange(item.value); }}>
                <span class="ws-choice">{item.label}</span><Show when={item.value === props.value}><Icon name="check" size={13} /></Show>
              </DropdownMenu.Item>
            )}
          </For>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

/** A centred state in place of rows: loading, empty, failed or off. */
export function Blank(props: { title: string; body: string; action?: { label: string; run: () => void; disabled?: boolean } }) {
  return (
    <div class="ws-blank">
      <strong>{props.title}</strong>
      <span>{props.body}</span>
      <Show when={props.action}>
        {action => <button type="button" class="pc-action" data-primary="true" disabled={action().disabled} onClick={() => action().run()}>{action().label}</button>}
      </Show>
    </div>
  );
}

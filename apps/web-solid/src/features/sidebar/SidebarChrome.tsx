import { Show } from "solid-js";
import { formatKeys } from "@/core/keys";
import { navigate, setSidebarVisible, view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { Tooltip } from "@/ui/primitives";
import { newChat, newProject, openPlugins } from "./actions";

export function SidebarNav(props: { onNewThread?: () => void; onNewProject?: () => void; onNavigate?: (route: "plugins" | "pullRequests") => void; onConnect?: () => void }) {
  const row = (label: string, icon: string, onClick: () => void, current?: () => boolean) => (
    <button type="button" class="sb-nav-row" aria-current={current?.() ? "page" : undefined} onClick={onClick}>
      <Icon name={icon} size={14} />
      <span>{label}</span>
    </button>
  );
  return (
    <nav class="sb-nav" aria-label="Main">
      {row("New thread", "chat-round-line", () => props.onNewThread ? props.onNewThread() : newChat())}
      {row("New project", "folder", props.onNewProject ?? newProject, () => view.route.kind === "newProject")}
      {row("Plugins", "settings-plugins", () => props.onNavigate ? props.onNavigate("plugins") : openPlugins(), () => view.route.kind === "plugins")}
      {row("Pull requests", "pull-request", () => props.onNavigate ? props.onNavigate("pullRequests") : navigate({ kind: "pullRequests" }), () => view.route.kind === "pullRequests")}
      <Show when={props.onConnect}>{connect => row("Connect computer", "plus", connect())}</Show>
    </nav>
  );
}

/** Show the app name and sidebar toggle in a 36px title strip. */
export function SidebarTitle(props: { onToggle?: () => void }) {
  return (
    <div class="sb-title">
      <Icon name="zuse-logo" size={16} />
      <span class="sb-title-text">Zuse (Beta)</span>
      <Tooltip content={`Hide projects panel · ${formatKeys("mod+b")}`}>
        <button type="button" class="sb-fbtn" aria-label="Hide projects panel" onClick={() => props.onToggle ? props.onToggle() : setSidebarVisible(false)}>
          <Icon name="split-columns" size={14} />
        </button>
      </Tooltip>
    </div>
  );
}

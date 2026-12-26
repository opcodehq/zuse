import { canStep, narrowLayout, setSidebarVisible, stepHistory } from "@/core/view";
import { formatKeys } from "@/core/keys";
import { newChat } from "@/features/sidebar/actions";
import { Icon } from "@/ui/Icon";
import { SidebarGlyph } from "@/ui/SidebarGlyph";
import { Show } from "solid-js";

/** Desktop's top-left cluster (shell.rs render_titlebar_cluster), shown while the sidebar is hidden: bring the
    sidebar back, Back and Forward, and a new thread. A narrow window has room for the first only. */
export function WindowControls() {
  const button = (label: string, icon: string, onClick: () => void, enabled: () => boolean = () => true) => (
    <button type="button" class="icon-btn ws-cluster-btn" aria-label={label} title={label} disabled={!enabled()} onClick={onClick}>
      <Icon name={icon} size={14} />
    </button>
  );
  return (
    <div class="ws-cluster">
      <button type="button" class="icon-btn ws-cluster-btn" aria-label="Show sidebar" title={`Show sidebar · ${formatKeys("mod+b")}`} onClick={() => setSidebarVisible(true)}>
        <SidebarGlyph open={false} side="left" />
      </button>
      <Show when={!narrowLayout()}>
        <span class="ws-cluster-group">
          {button("Back", "arrow-left", () => stepHistory(-1), () => canStep(-1))}
          {button("Forward", "arrow-right", () => stepHistory(1), () => canStep(1))}
        </span>
        {button("New thread", "plus", () => newChat())}
      </Show>
    </div>
  );
}

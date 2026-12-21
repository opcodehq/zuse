import { For } from "solid-js";
import { Avatar } from "./Avatar";
import { type InternTemplate, STARTER_TEMPLATES } from "./templates";

export function StarterTemplates(props: {
  selectedId: string | null;
  onSelect: (template: InternTemplate) => void;
}) {
  return (
    <div class="zp-templates" role="group" aria-label="Start from a template">
      <span class="zp-templates-label">Start from a template</span>
      <div class="zp-template-grid">
        <For each={STARTER_TEMPLATES}>
          {(template) => {
            const active = () => props.selectedId === template.id;
            return (
              <button
                type="button"
                class="zp-template-card"
                aria-pressed={active() ? "true" : "false"}
                title={template.tagline}
                onClick={() => props.onSelect(template)}
              >
                <Avatar avatar={template.avatar} size={22} />
                <span class="zp-template-copy">
                  <strong>{template.label}</strong>
                  <small>{template.suggestedSchedule}</small>
                </span>
              </button>
            );
          }}
        </For>
      </div>
    </div>
  );
}

import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Popover } from "@kobalte/core/popover";
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { newProject } from "./actions";
import { projectKey, projectList, projectRemotes } from "./model";
import { option, setOption } from "./prefs";
import { ProjectAvatar } from "./Row";

/** The project picker behind the filter chip and the Threads heading's folder button. */
export function FilterMenu(props: { projects?: () => { key: string; spaceId: string | null; name: string }[]; value?: () => string | null; onSelect?: (key: string | null) => void; onNewProject?: () => void; trigger: (triggerProps: Record<string, unknown>) => JSX.Element; placement: "bottom-start" | "bottom-end" }) {
  const [open, setOpen] = createSignal(false);
  const [text, setText] = createSignal("");
  const [active, setActive] = createSignal(0);
  const filter = () => props.value ? props.value() : option("spaceFilter");
  const filterKey = () => {
    const id = filter();
    const space = id ? state.spaces[id] : undefined;
    return space ? projectKey(space) : id;
  };
  const rows = createMemo(() => {
    const needle = text().trim().toLowerCase();
    const projects = (props.projects ? props.projects() : projectList()).filter((p) => !needle || p.name.toLowerCase().includes(needle));
    return [...(needle ? [] : [{ key: "", spaceId: null as string | null, name: "All projects" }]), ...projects, { key: "new", spaceId: null, name: "New project" }];
  });
  const choose = (row: { key: string; spaceId: string | null }) => {
    setOpen(false);
    if (row.key === "new") return props.onNewProject ? props.onNewProject() : newProject();
    if (props.onSelect) props.onSelect(row.key || null); else setOption("spaceFilter", row.spaceId);
  };
  return (
    <Popover
      open={open()}
      onOpenChange={(next) => {
        setOpen(next);
        if (next) {
          setText("");
          setActive(0);
        }
      }}
      placement={props.placement}
      gutter={4}
    >
      <Popover.Trigger as={(p: Record<string, unknown>) => props.trigger(p)} />
      <Popover.Portal>
        <Popover.Content class="menu sb-filter-menu" aria-label="Filter by project">
          <input
            class="field sb-filter-search"
            placeholder="Search projects"
            aria-label="Search projects"
            aria-controls="sb-filter-list"
            aria-activedescendant={`sb-filter-${active()}`}
            value={text()}
            autofocus
            onInput={(e) => {
              setText(e.currentTarget.value);
              setActive(0);
            }}
            onKeyDown={(e) => {
              const count = rows().length;
              if (e.key === "ArrowDown") setActive((active() + 1) % count);
              else if (e.key === "ArrowUp") setActive((active() + count - 1) % count);
              else if (e.key === "Enter") {
                const row = rows()[active()];
                if (row) choose(row);
              } else return;
              e.preventDefault();
              document.getElementById(`sb-filter-${active()}`)?.scrollIntoView({ block: "nearest" });
            }}
          />
          <div class="sb-filter-list" id="sb-filter-list" role="listbox" aria-label="Projects">
            <For each={rows()}>
              {(row, index) => {
                const selected = () => (row.key === "" ? !filter() : row.key !== "new" && row.key === filterKey());
                const space = () => (row.spaceId ? state.spaces[row.spaceId] : undefined);
                return (
                  <>
                    <Show when={row.key === "new"}>
                      <div class="menu-sep" />
                    </Show>
                    <div
                      id={`sb-filter-${index()}`}
                      class="menu-item"
                      role="option"
                      aria-selected={(selected()) ? "true" : "false"}
                      data-highlighted={active() === index() ? "" : undefined}
                      onPointerMove={() => setActive(index())}
                      onClick={() => choose(row)}
                    >
                      <Show
                        when={space()}
                        fallback={<Icon name={row.key === "new" ? "plus" : "folder"} size={14} />}
                      >
                        {(s) => <ProjectAvatar name={row.name} remotes={projectRemotes(s())} />}
                      </Show>
                      <span style={{ flex: 1, "min-width": 0, overflow: "hidden", "text-overflow": "ellipsis", "white-space": "nowrap" }}>{row.name}</span>
                      <Show when={selected()}>
                        <span class="sb-menu-check"><Icon name="check" size={14} /></span>
                      </Show>
                    </div>
                  </>
                );
              }}
            </For>
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}


// The workspace's first visit after setup: pick a starter task and it runs in the cloud while you look around.
import { Icon } from "@/ui/Icon";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { owner, ownerKey } from "../account";
import "./onboarding.css";

export interface Starter { id: string; group: string; icon: string; title: string; description: string; result: "Write-up" | "Pull request"; prompt: string }
export const STARTERS: Starter[] = [
  {
    id: "explain", group: "Understand the code", icon: "folder-tree", title: "Explain this repository", result: "Write-up",
    description: "Maps the layout, entry points and build tooling, and lists the files to read first.",
    prompt: "Give me a tour of this repository: the languages and frameworks it uses, what each top-level directory is for, the main entry points, and the files a new contributor should read first. Write it up here and don't change any files.",
  },
  {
    id: "tests", group: "Understand the code", icon: "checklist", title: "Review the test suite", result: "Write-up",
    description: "Runs the tests, then reports what fails, what's slow, and what's untested.",
    prompt: "Run this repository's test suite. Report which tests fail and why, which are slowest, and which important areas have no tests. Write it up here and don't change any files.",
  },
  {
    id: "bug", group: "Make a change", icon: "danger-triangle", title: "Fix a real bug", result: "Pull request",
    description: "Finds a bug it can reproduce, fixes it, and adds a test that proves the fix.",
    prompt: "Find one real bug in this repository that you can reproduce. Fix it with the smallest change that works, add a test that fails before the fix and passes after, and open a pull request explaining the bug.",
  },
  {
    id: "readme", group: "Make a change", icon: "document", title: "Bring the README up to date", result: "Pull request",
    description: "Checks the setup and usage instructions against the code and corrects what drifted.",
    prompt: "Compare the README's setup and usage instructions with how the code actually works today. Correct anything out of date or missing, verify each command you document, and open a pull request.",
  },
  {
    id: "coverage", group: "Make a change", icon: "check-circle", title: "Add tests where they matter", result: "Pull request",
    description: "Picks an important module with no tests and covers it with focused ones.",
    prompt: "Find the most important module in this repository that has little or no test coverage. Add focused tests for its key behavior using the project's existing test setup, make sure they pass, and open a pull request.",
  },
  {
    id: "cleanup", group: "Make a change", icon: "trash-bin-minimalistic", title: "Remove unused code", result: "Pull request",
    description: "Deletes dead code and unused dependencies, then runs the checks to confirm.",
    prompt: "Find code and dependencies in this repository that nothing uses. Remove them, run the build and tests to confirm nothing breaks, and open a pull request listing what was removed.",
  },
];

const storageKey = (key: string) => `zuse.web.first-task.v1:${key}`;
const [closedHere, setClosedHere] = createSignal<string[]>([]);
export const firstTaskClosed = () => {
  const key = ownerKey(owner());
  if (!key) return true;
  if (closedHere().includes(key)) return true;
  try { return localStorage.getItem(storageKey(key)) === "closed"; } catch { return false; }
};
export function closeFirstTask() {
  const key = ownerKey(owner());
  if (!key) return;
  try { localStorage.setItem(storageKey(key), "closed"); } catch { /* Kept for this tab below. */ }
  setClosedHere(keys => [...keys, key]);
}

export function FirstTask(props: { repository: string; onStart: (starter: Starter) => void }) {
  const [picked, setPicked] = createSignal(STARTERS[0]!.id);
  const groups = [...new Set(STARTERS.map(starter => starter.group))];
  const onKey = (event: KeyboardEvent) => { if (event.key === "Escape") closeFirstTask(); };
  document.addEventListener("keydown", onKey);
  onCleanup(() => document.removeEventListener("keydown", onKey));
  const start = () => {
    const starter = STARTERS.find(row => row.id === picked());
    if (!starter) return;
    closeFirstTask();
    props.onStart(starter);
  };
  return (
    <div class="ob-scrim" onMouseDown={event => { if (event.target === event.currentTarget) closeFirstTask(); }}>
      <div class="ft" role="dialog" aria-modal="true" aria-labelledby="ft-title">
        <header class="ft-head">
          <div>
            <h2 id="ft-title" class="ob-dialog-title">Pick a first task</h2>
            <p class="ft-sub">It runs on <span class="ft-repo"><Icon name="site-github" size={12} />{props.repository}</span> in a cloud computer and reports back here.</p>
          </div>
          <button type="button" class="ob-close" aria-label="Close" onClick={closeFirstTask}><Icon name="close" size={14} /></button>
        </header>
        <div class="ft-groups" role="radiogroup" aria-label="Starter tasks">
          <For each={groups}>
            {group => (
              <section class="ft-group">
                <h3>{group}</h3>
                <div class="ft-grid">
                  <For each={STARTERS.filter(starter => starter.group === group)}>
                    {starter => (
                      <button type="button" class="ft-card" role="radio" aria-checked={picked() === starter.id ? "true" : "false"} onClick={() => setPicked(starter.id)} onDblClick={() => { setPicked(starter.id); start(); }}>
                        <span class="ft-card-head">
                          <Icon name={starter.icon} size={14} />
                          <span class="ft-card-title">{starter.title}</span>
                          <span class="ob-check" aria-hidden="true"><Show when={picked() === starter.id}><Icon name="check" size={11} /></Show></span>
                        </span>
                        <span class="ft-card-text">{starter.description}</span>
                        <span class="ft-tag">{starter.result}</span>
                      </button>
                    )}
                  </For>
                </div>
              </section>
            )}
          </For>
        </div>
        <footer class="ft-foot">
          <button type="button" class="ob-quiet" onClick={closeFirstTask}>Skip</button>
          <button type="button" class="ob-primary ft-start" onClick={start}>Start task</button>
        </footer>
      </div>
    </div>
  );
}

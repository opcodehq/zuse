// The global pull-request destination, using the same repository and detail views as the workspace.
import type { Chat, Space } from "@/core/protocol";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { spaceName } from "@/features/sidebar/model";
import { PageBar } from "@/features/workspace/PageBar";
import { PullRequest } from "@/features/workspace/PullRequest";
import { targetForChat, targetMemoOptions, sameTarget, type Target } from "@/features/workspace/store";
import { Button, Menu } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { Icon } from "@/ui/Icon";
import { createMemo, createSignal, Show } from "solid-js";
import "./pull-requests.css";

function projectTarget(space: Space): Target {
  const selected = view.selectedChatId ? state.chats[view.selectedChatId] : undefined;
  const chat: Chat | undefined = selected?.spaceId === space.id ? selected : Object.values(state.chats).find(row => row.spaceId === space.id && row.deviceId === space.deviceId && !row.archived && !row.parentChatId);
  return chat ? targetForChat(chat.id)! : {
    chatId: "", deviceId: space.deviceId, targetDeviceId: space.deviceId === state.localDeviceId ? null : space.deviceId,
    cwd: space.path, archived: false, space, git: space.gitDetected,
    local: space.deviceId === state.localDeviceId, branch: null, repoPath: space.path,
  };
}

export function PullRequestsPage() {
  const [repository, setRepository] = createSignal("");
  const [repositoryInput, setRepositoryInput] = createSignal("");
  const [pickerOpen, setPickerOpen] = createSignal(false);
  const [project, setProject] = createSignal<string | null>(null);
  const projects = createMemo(() => Object.values(state.spaces).filter(space => space.gitDetected).sort((a, b) => spaceName(a).localeCompare(spaceName(b))));
  const space = () => {
    const selected = view.selectedChatId ? state.chats[view.selectedChatId]?.spaceId : null;
    return projects().find(row => row.id === (project() ?? selected)) ?? projects()[0];
  };
  const target = createMemo(() => { const selected = space(); return selected ? projectTarget(selected) : state.localDeviceId ? { chatId: "", deviceId: state.localDeviceId, targetDeviceId: null, cwd: null, archived: false, space: null, git: false, local: true, branch: null, repoPath: null } : null; }, targetMemoOptions);
  const selection = createMemo(() => ({ target: target(), repository: repository() }), { equals: (a, b) => sameTarget(a.target, b.target) && a.repository === b.repository });
  return (
    <>
    <PageBar />
    <section class="pr-page" aria-label="Pull requests">
      <header class="pr-page-header">
        <h1>Pull requests</h1>
        <Show when={projects().length}>
          <Menu trigger={trigger => <button {...trigger} type="button" class="btn pr-project" aria-label="Pull request project"><Icon name="folder" size={14} />{space() ? spaceName(space()!) : "Project"}<Icon name="alt-arrow-down" size={12} /></button>}
            items={projects().map(row => ({ label: spaceName(row), onSelect: () => { setProject(row.id); setRepository(""); } }))} />
        </Show>
        <Popover open={pickerOpen()} onOpenChange={setPickerOpen} placement="bottom-end">
          <Popover.Trigger class="btn pr-project" aria-label="Choose repository"><Icon name="pull-request" size={14} /><span>{repository() || "Repository"}</span><Icon name="alt-arrow-down" size={12} /></Popover.Trigger>
          <Popover.Portal><Popover.Content class="ws-popover pr-repository-picker">
            <form onSubmit={event => { event.preventDefault(); const value = repositoryInput().trim(); if (/^[^/\s]+\/[^/\s]+$/.test(value)) { setRepository(value); setPickerOpen(false); } }}>
              <label for="pr-repository">Repository</label>
              <input id="pr-repository" aria-label="Repository owner/name" placeholder="owner/repository" value={repositoryInput()} onInput={event => setRepositoryInput(event.currentTarget.value)} required pattern="\s*[^\/\s]+\/[^\/\s]+\s*" autofocus />
              <Button type="submit" size="sm">Open repository</Button>
            </form>
          </Popover.Content></Popover.Portal>
        </Popover>
      </header>
      <Show when={selection().target && selection()} keyed fallback={<div class="pr-page-empty"><Icon name="pull-request" size={28} /><h2>Choose a Git project</h2><p>Pull requests from your projects appear here.</p></div>}>
        {selected => <PullRequest target={selected.target!} repository={selected.repository || undefined} active={true} listFirst />}
      </Show>
    </section>
    </>
  );
}

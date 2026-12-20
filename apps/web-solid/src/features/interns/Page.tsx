import { UsageButton } from "@/features/settings/usage/ScopedUsage";
import { Popover } from "@kobalte/core/popover";
import "./chat.css";
import { targetForChat, workspace, type Target } from "@/features/workspace/store";
import { panelFor, pageKey, showPage, closePage } from "./panel";
import { workerStatus } from "./threads-model";
import { createEffect, createMemo, createSignal, For, Show, lazy } from "solid-js";
import { state } from "@/core/store";
import { navigate, narrowLayout, openChat, setSidebarVisible, setView, sidebarVisible, view } from "@/core/view";
import type { Intern, InternAction } from "@/core/intern-types";
import { Decision } from "./Decision";
import { Composer } from "@/features/composer";
import { Transcript } from "@/features/transcript";
import { BottomTerminal } from "@/features/workspace/BottomTerminal";
import { TopBar } from "@/features/workspace";
import { PageBar } from "@/features/workspace/PageBar";
import { Button, Dialog, IconButton, Menu } from "@/ui/primitives";
import { Icon } from "@/ui/Icon";
import { Avatar, avatarOf, moodOf } from "./Avatar";
import { now } from "@/features/sidebar/util";
import { Issues, IssuePage } from "./Issues";
import { OverviewSections } from "./OverviewSections";
import { Threads } from "./Threads";
import { Drive, FileDialogs } from "./Drive";
import {
  act,
  command,
  commandState,
  inspectorOpen,
  loadResources,
  openIntern,
  selectedIntern,
  setInspectorOpen,
  setTab,
  statusLabel,
  tab,
  type Tab,
} from "./state";
import { CommandAlert } from "./Alert";
import { clearCloudInternError, cloudInterns, computerOf, deleteCloudIntern, hostedInterns, inCloudComputer, tellHost } from "./cloud";
import { overviewStatus } from "./cloud-model";
import { CloudInternPage } from "./CloudIntern";
import { Automations } from "./Automations";
import "./interns.css";
const Agents=lazy(()=>import("@/features/workspace/AgentsPanel").then(module=>({default:module.Agents})));
const Changes=lazy(()=>import("@/features/workspace/Changes").then(module=>({default:module.Changes})));
const PullRequest=lazy(()=>import("@/features/workspace/PullRequest").then(module=>({default:module.PullRequest})));

/** In the hosted app an Intern's page is its cloud computer's; there this component shows the Intern itself. */
export function InternPage() {
  return <Show when={hostedInterns()} fallback={<LocalInternPage />}><CloudInternPage /></Show>;
}
function LocalInternPage() {
  // A cloud Intern's threads run on computers of their own, which only the app around this frame can open.
  createEffect(() => {
    const z = inCloudComputer() ? selectedIntern() : undefined;
    const worker = z?.workers.find(w => w.chatId === view.selectedChatId && w.queuePosition === undefined && !state.chats[w.chatId]);
    return z && worker && z.coordinatorChatId && !z.workers.some(w => w.chatId === z.coordinatorChatId) ? `${z.id}\u0000${worker.chatId}\u0000${z.coordinatorChatId}` : "";
  }, key => {
    if (!key) return;
    const [internId, chatId, home] = key.split("\u0000") as [string, string, string];
    tellHost({ kind: "thread", internId, chatId });
    openChat(home);
  });
  createEffect(()=>[selectedIntern()?.id,view.selectedChatId,view.rightPanel] as const,([id,chatId,panel])=>{
    if(!id || !chatId) return;
    const url=workspace.changeRequests[chatId]?.changeRequest?.url;
    if(panel === "changes" || (panel === "pullRequest" && url)) {
      showPage(id,panel === "changes" ? {kind:"diff",chatId} : {kind:"pr",chatId,url:url!});
      setInspectorOpen(true);setView(draft=>{draft.rightPanel=null;});
    }
  });
  createEffect(
    () => {
      const z = selectedIntern();
      return z
        ? `${z.id}:${z.revision}:${z.activityRevision}:${state.epoch}`
        : "";
    },
    () => {
      const z = selectedIntern();
      if (z) void loadResources(z);
    },
  );
  return (
    <>
      <CommandAlert />
      <Show when={selectedIntern()} fallback={<Directory />}>
        {(z) => (
          <div class="zp-page" data-inspector={inspectorOpen() && !view.rightPanel ? "true" : undefined}>
            <div class="zp-conversation">
              <div class="zp-context">
                <div class="zp-context-tools">
                  <Show when={!sidebarVisible() || narrowLayout()}>
                    <IconButton icon="split-columns" label="Show sidebar" size="sm" iconSize={16} onClick={() => setSidebarVisible(true)} />
                  </Show>
                  <Popover placement="bottom-start" gutter={8}>
                    <Popover.Trigger class="zp-more" aria-label="Conversations and tools" title="Conversations and tools">
                      <Icon name="more-horizontal" size={18} />
                    </Popover.Trigger>
                    <Popover.Portal>
                      <Popover.Content class="ws-popover zp-conversation-tools" aria-label="Conversations and tools">
                        <TopBar sidebarButton={false} usage={false} />
                        <UsageButton lazy scope={{ internId: z().id, targetDeviceId: z().config.homeDeviceId }}
                          breakdown="intern" activity={z().activityRevision} />
                      </Popover.Content>
                    </Popover.Portal>
                  </Popover>
                </div>
                <button class="zp-context-name" onClick={() => openIntern(z())}>
                  <Avatar avatar={avatarOf(z())} image={z().config.avatarImage} size={24} mood={moodOf(z(), now())} />
                  <strong>{z().config.name}</strong>
                  <span class="zp-role">·&nbsp;
                    {view.selectedChatId === z().coordinatorChatId
                      ? "Coordinator"
                      : "Thread"}
                  </span>
                </button>
                <Button
                  size="sm"
                  class="zp-inspect-toggle"
                  aria-label={inspectorOpen() && !view.rightPanel ? "Hide Intern" : "Show Intern"}
                  onClick={() => { if (view.rightPanel) { setView(draft => { draft.rightPanel = null; }); setInspectorOpen(true); } else setInspectorOpen(!inspectorOpen()); }}
                >
                  <span>{inspectorOpen() && !view.rightPanel ? "Hide Intern" : "Show Intern"}</span>
                  <Icon name="widget" size={16} />
                </Button>
              </div>
              <div class="app-chat"><Show when={z().workers.find(worker=>worker.chatId===view.selectedChatId && (worker.queuePosition !== undefined || !state.chats[worker.chatId]))} fallback={<><Transcript showTabs={false} /><Composer /></>}>{worker => <div class="zp-thread-placeholder"><Icon name="clock-circle" size={28} /><h2>{workerStatus(worker())}</h2><p>{worker().objective}</p><span>{worker().queuePosition !== undefined ? "This thread will start automatically when a worker slot is available." : "Preparing this thread’s conversation…"}</span></div>}</Show></div>
              <BottomTerminal />
            </div>
            <Show when={inspectorOpen() && !view.rightPanel}>
              <Inspector intern={z()} />
            </Show>
          </div>
        )}
      </Show>
    </>
  );
}
function Directory() {
  const [archived, setArchived] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const visible = createMemo(() => state.interns.filter(z => (archived() || z.status !== "archived") && `${z.config.name} ${z.config.purpose}`.toLowerCase().includes(query().toLowerCase())));
  return (
    <>
    <PageBar />
    <div class="zp-directory">
      <div class="zp-section-heading">
        <h1>Interns</h1>
        <Button
          variant="primary"
          onClick={() => navigate({ kind: "newIntern" })}
        >
          New Intern
        </Button>
      </div>
      <p class="zp-muted">
        Captains for your projects, with their own conversations, threads,
        issues and shared notes.
      </p>
      <div class="zp-directory-tools"><label class="zp-search"><Icon name="palette-search" size={14} /><input aria-label="Search Interns" placeholder="Find an Intern…" value={query()} onInput={e => setQuery(e.currentTarget.value)} /></label>
      <label class="zp-check">
        <input
          type="checkbox"
          checked={archived()}
          onChange={(e) => setArchived(e.currentTarget.checked)}
        />
        Show archived
      </label></div>
      <Show when={!state.internsReady}>
        <p>Loading Interns…</p>
      </Show>
      <Show when={state.internsError}>
        <p role="alert">{state.internsError}</p>
      </Show>
      <div class="zp-directory-grid">
        <For
          each={visible()}
        >
          {(z) => (
            <button
              class="zp-card zp-directory-card"
              onClick={() => openIntern(z)}
            >
              <Avatar avatar={avatarOf(z)} image={z.config.avatarImage} size={42} />
              <h2>{z.config.name}</h2>
              <p>{z.config.purpose || "Your project captain"}</p>
              <span class="zp-muted">
                {statusLabel(z.status)} · {z.workers.length} threads ·{" "}
                {z.issues.filter(issue => !["done","canceled"].includes(issue.details.status)).length} open issues
              </span>
            </button>
          )}
        </For>
      </div>
      <Show when={state.internsReady && !state.internsError && !visible().length}>
        <div class="zp-empty">
          <Icon name="tool-agent" size={28} /><strong>{state.interns.length ? "No matching Interns" : "A captain for your next project"}</strong><p>{state.interns.length ? "Try another search or include archived Interns." : "Create an Intern to coordinate tasks, threads, and shared notes."}</p>
        </div>
      </Show>
    </div>
    </>
  );
}
function Inspector(props: { intern: Intern }) {
  const [confirm, setConfirm] = createSignal<"delete" | "archive" | null>(null);
  const tabs = (): Tab[] => ["overview", "issues", "threads", "drive"];
  const panel = () => panelFor(props.intern.id);
  const label = (page: import("./panel").PanelPage) => page.kind === "issue" ? `ZAP-${props.intern.issues.find(issue=>issue.id===page.id)?.number ?? "?"}` : page.kind === "file" ? page.path.split("/").at(-1)! : page.kind === "pr" ? `#${page.url.split("/").at(-1)}` : page.kind === "agent" ? page.title ?? "Agent" : page.kind === "diff" ? "Changes" : "History";
  const target = (chatId:string): Target => targetForChat(chatId) ?? {chatId,deviceId:props.intern.config.homeDeviceId,targetDeviceId:props.intern.config.homeDeviceId,cwd:null,archived:false,space:null,git:false,local:false,branch:null,repoPath:null};
  const openIssue = (id:string) => showPage(props.intern.id,{kind:"issue",id});
  const fresh = async () => {
    try {
      const z = await command(props.intern.id, { type: "freshConversation" });
      if (z) {
        await Promise.resolve();
        openIntern(z);
      }
    } catch {
      /* shared alert */
    }
  };
  const cloud = () => computerOf(props.intern.id) !== null;
  const finish = async () => {
    // A cloud Intern goes with its computer, so the service deletes both.
    if (confirm() === "delete" && cloud()) {
      if (await deleteCloudIntern(props.intern.id)) { setConfirm(null); navigate({ kind: "interns", internId: "" }); }
      return;
    }
    const action: InternAction =
      confirm() === "delete"
        ? { type: "delete" }
        : { type: "setStatus", status: "archived" };
    try {
      await command(props.intern.id, action);
      setConfirm(null);
      if (action.type === "delete") navigate({ kind: "interns", internId: "" });
    } catch {
      /* shared alert */
    }
  };
  return (
    <aside class="zp-inspector" aria-label="Intern inspector">
      <header class="zp-inspector-header">
        <Menu
          trigger={(attrs) => (
            <Button {...attrs} aria-label="Intern actions">
              <Icon name="more-horizontal" size={14} />
            </Button>
          )}
          items={[
            {
              label: "Intern settings",
              onSelect: () =>
                navigate({ kind: "newIntern", internId: props.intern.id }),
            },
            { label: "Fresh conversation", onSelect: () => void fresh() },
            { label: "Version history", icon:"history", onSelect:()=>showPage(props.intern.id,{kind:"history"}) },
            { label: "Drive", icon:"folder-open", onSelect:()=>setTab("drive") },
            {
              label: props.intern.status === "active" ? "Pause" : "Resume",
              onSelect: () =>
                act(props.intern.id, {
                  type: "setStatus",
                  status: props.intern.status === "active" ? "paused" : "active",
                }),
            },
            {
              label: "Stop Intern",
              onSelect: () =>
                act(props.intern.id, { type: "setStatus", status: "stopped" }),
            },
            { label: "Archive Intern", onSelect: () => setConfirm("archive") },
            {
              label: "Delete Intern",
              danger: true,
              onSelect: () => setConfirm("delete"),
            },
          ]}
        />
        <Button size="sm" icon="close" aria-label="Close Intern inspector" onClick={() => setInspectorOpen(false)} />
      </header>
      <nav class="zp-tabs" aria-label="Intern sections">
        <For each={tabs()}>
          {(name) => (
            <button
              aria-label={name[0]!.toUpperCase() + name.slice(1)}
              title={name[0]!.toUpperCase() + name.slice(1)}
              aria-current={tab() === name ? "page" : undefined}
              onClick={() => setTab(name)}
            >
              <Icon
                name={
                  {
                    overview: "widget",
                    issues: "checklist",
                    threads: "chat-round-line",
                    drive: "folder-open",
                    history: "history",
                  }[name]
                }
                size={13}
              />
              <span class="zp-tab-label">
                <span>{name[0]!.toUpperCase() + name.slice(1)}</span>
              </span>
            </button>
          )}
        </For>
        <For each={panel().open}>{page => <div class="zp-page-tab" data-active={pageKey(panel().active)===pageKey(page)?"true":undefined}><button type="button" class="zp-page-tab-title" title={page.kind === "issue" ? props.intern.issues.find(issue=>issue.id===page.id)?.details.title : page.kind === "file" ? page.path : label(page)} onClick={()=>showPage(props.intern.id,page)}>{label(page)}</button><button type="button" class="zp-page-tab-close" aria-label={`Close ${label(page)}`} onClick={()=>closePage(props.intern.id,page)}><Icon name="close" size={11} /></button></div>}</For>
      </nav>
      <div class="zp-inspector-body" data-workspace={["agent","diff","pr"].includes(panel().active.kind)?"true":undefined}>
        <Show when={tab() === "overview"}>
          <Overview intern={props.intern} onOpenIssue={openIssue} />
        </Show>
        <Show when={tab() === "issues"}>
          <Issues intern={props.intern} onOpen={openIssue} />
        </Show>
        <Show when={tab() === "threads"}>
          <Threads intern={props.intern} />
        </Show>
        <Show when={tab() === "drive"}><Drive intern={props.intern} history={false} onOpen={path=>showPage(props.intern.id,{kind:"file",path})} /></Show>
        <For each={panel().open}>{page=><section class="zp-page-surface" hidden={pageKey(panel().active)!==pageKey(page)}>
          <Show when={page.kind === "issue"}><IssuePage intern={props.intern} id={page.kind === "issue" ? page.id : ""} onOpen={openIssue} onOpenPr={(url,chatId)=>showPage(props.intern.id,{kind:"pr",url,chatId})} /></Show>
          <Show when={page.kind === "file"}><Drive intern={props.intern} history={false} path={page.kind === "file" ? page.path : ""} /></Show>
          <Show when={page.kind === "history"}><Drive intern={props.intern} history /></Show>
          <Show when={page.kind === "agent"}>{page.kind === "agent" && <Agents chatId={page.chatId} docId={page.docId} active={pageKey(panel().active)===pageKey(page)} />}</Show>
          <Show when={page.kind === "diff" && pageKey(panel().active)===pageKey(page)}>{page.kind === "diff" && <Changes target={target(page.chatId)} />}</Show>
          <Show when={page.kind === "pr" && pageKey(panel().active)===pageKey(page)}>{page.kind === "pr" && <PullRequest target={target(page.chatId)} url={page.url} active onBack={()=>closePage(props.intern.id,page)} />}</Show>
        </section>}</For>
      </div>
      <FileDialogs intern={props.intern} />
      <Dialog
        open={!!confirm()}
        onOpenChange={(open) => {
          if (!open) { setConfirm(null); clearCloudInternError(); }
        }}
        title={confirm() === "delete" ? "Delete Intern?" : "Archive Intern?"}
        description={
          confirm() === "delete"
            ? cloud() ? "Delete this Intern? Its cloud computer is deleted with it." : "Delete this Intern? Its threads and documents are kept."
            : "The Intern and all its worker threads will be archived."
        }
        footer={
          <>
            <Button onClick={() => setConfirm(null)}>Cancel</Button>
            <Button
              variant="danger"
              disabled={commandState.busy || !!cloudInterns.deleting}
              onClick={() => void finish()}
            >
              {confirm() === "delete" ? "Delete Intern" : "Archive Intern"}
            </Button>
          </>
        }
      >
        <Show when={cloudInterns.deleteError}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
      </Dialog>
    </aside>
  );
}
function Overview(props: { intern: Intern; onOpenIssue: (id:string)=>void }) {
  const [decision,setDecision]=createSignal<string|null>(null);
  const working=()=>props.intern.workers.filter(worker=>worker.queuePosition === undefined && state.sessions[worker.chatId]?.status === "working").length;
  const line=()=>overviewStatus(props.intern,working(),statusLabel(props.intern.status),computerOf(props.intern.id));
  return <>
    <div class="zp-overview-hero"><Avatar avatar={avatarOf(props.intern)} image={props.intern.config.avatarImage} size={40} mood={moodOf(props.intern, now())} /><div><h2>{props.intern.config.name}</h2><span class="zp-overview-status" data-status={props.intern.status} data-danger={line().danger?"true":undefined}><i />{line().text}</span></div><Show when={["active","paused"].includes(props.intern.status)}><Button size="sm" onClick={()=>act(props.intern.id,{type:"setStatus",status:props.intern.status === "active" ? "paused":"active"})}>{props.intern.status === "active" ? "Pause":"Resume"}</Button></Show></div>
    <Show when={props.intern.config.purpose.trim()}><p class="zp-purpose">{props.intern.config.purpose}</p></Show>
    <OverviewSections intern={props.intern} onOpenIssue={props.onOpenIssue} onOpenDecision={setDecision} />
    <Automations intern={props.intern} />
    <Show when={props.intern.config.repositories.length}><h3>Repositories</h3><div class="zp-repository-chips"><For each={props.intern.config.repositories}>{repo=><span><Icon name="folder" size={13} />{state.spaces[repo.spaceId]?.name ?? state.spaces[repo.spaceId]?.path ?? repo.spaceId}</span>}</For></div></Show>
    <Show when={props.intern.decisions.find(item=>item.id===decision() && item.answer===null)}>{item=><Dialog open onOpenChange={open=>{if(!open)setDecision(null);}} title="Your decision"><Decision intern={props.intern} decision={item()} onDone={()=>setDecision(null)} /></Dialog>}</Show>
  </>;
}

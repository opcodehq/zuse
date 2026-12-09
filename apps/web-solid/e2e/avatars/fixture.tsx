import "@/ui/tokens.css";
import "@/ui/primitives.css";
import "@/shell/shell.css";
import "@/features/sidebar/sidebar.css";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { setState } from "@/core/store";
import { ProjectAvatar } from "@/features/sidebar/Row";
import { Avatar as PullRequestAvatar } from "@/features/workspace/PullRequest";
import "@/features/workspace/workspace.css";

// One pixel, as the engine sends it: the file bytes in base64.
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const calls: { method: string; params: unknown }[] = [];
Object.assign(rpc, {
  call: async (method: string, params: unknown) => {
    calls.push({ method, params });
    return method === M.RESOLVE_AVATAR ? { mimeType: "image/png", data: PNG } : null;
  },
  subscribe: () => ({ cancel() {} }),
});
setState((draft) => { draft.connection = { kind: "connected" }; });
render(
  () => (
    <>
      <span id="github"><ProjectAvatar name="zuse" remotes={["github.com/opcodehq/zuse"]} /></span>
      <span id="other"><ProjectAvatar name="Other" remotes={["gitlab.com/acme/app"]} /></span>
      <span id="pull-request"><PullRequestAvatar login="octocat" /></span>
    </>
  ),
  document.getElementById("root")!,
);
flush();
Object.assign(window, {
  __avatars: {
    calls,
    connection: (status: { kind: "connected" } | { kind: "reconnecting"; attempt: number }) => { setState((draft) => { draft.connection = status; }); flush(); },
  },
});

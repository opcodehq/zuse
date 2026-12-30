# Glossary

## Workspaces and people

**Workspace**: Where an account's work lives: its chats, projects, plugins, GitHub repositories, cloud computers, plan and settings. Every account always works inside one workspace; a workspace may have one member or many.
_Avoid_: Personal workspace, team, organization (in the product), org

**Member**: An account's place in one workspace, with a role (owner, admin or member). The same account has a separate membership in each workspace it joins.
_Avoid_: Seat, user (when the workspace matters)

**Selected workspace**: The workspace an account is working in on this device. There is always one; switching it switches everything a workspace owns.

**First workspace**: The workspace an account names during onboarding. It is an ordinary workspace: it opens by default and others can be invited into it.
_Avoid_: Personal, default org

**Local mode**: Using Zuse on one computer without signing in. Its work lives in a workspace that exists only on that computer and becomes the account's first workspace when someone signs in there.

**Member connection**: An AI subscription or sign-in a member connects inside one workspace, for that member's own cloud chats there. It never follows the account into other workspaces.
_Avoid_: Personal connection

**Shared connection**: An API key or plugin that a workspace's admins set up for every member to use.

**Local agent login**: A coding agent's own sign-in on one computer (for example Claude Code or Codex). It belongs to the computer, not to an account or workspace.

**Pasted key**: An API key, token or password pasted into the message box. The chat shows a chip with its name, and the computer that runs the chat keeps the value in a private file for a day.
_Avoid_: Secret chip, pending key

**1Password reference**: Text like `op://vault/item/field` that names a key in 1Password. Zuse saves the reference where it would save the key, and the computer that runs the agent reads the key when it needs it.
_Avoid_: Secret link, vault path

## Computers and conversations

**Cloud computer**: A hosted working environment with files and compute shared by its conversations.

**Conversation**: A message history and agent session on a computer. Multiple conversations on the same computer share its files.

**Cloud thread**: Work on a separate cloud computer, with its own checkout and conversations.

**Cloud preview**: A private HTTPS link to an app running on a cloud computer. Access ends when the app stops or the computer's authorization expires.

**Publication**: A versioned site or file copied from a cloud computer into private storage. Its link keeps working while the computer sleeps; account permissions control private and public access.

**Shared chat link**: A link that lets others watch a chat that runs on someone's own computer, without writing in it. It is for anyone who has it, who then gives a name, or for certain people, who sign in. It runs out after 24 hours unless its owner extends it. Not the same as sharing a cloud chat with members of a workspace.

**Agent orchestration**: Discovering agents, assigning work, exchanging messages, and collecting results across conversations and cloud threads.

**Intern**: A persistent AI coordinator with its own purpose, repository scope, instructions, versioned documents, backlog of issues, and automations. It works by delegating to ordinary worker threads and escalating decisions that need the user.
_Avoid_: Zapper, Zot

**Wrapped**: The story of one calendar year with agents, told as a deck of posters from late December. Each computer counts its own **Year**; one engine tells the **Story** of all of them.

**Durable command**: An accepted request whose identity and outcome can be recovered after a connection loss or restart.

**External connection**: An app's revocable access to selected projects on the computer it connects to and on the account's other computers. Reading conversations and running work are separate permissions.

**Live list**: One of a computer's lists (chats, projects, running work) held in memory on a phone and kept current by a single watch that carries only changes.

**Chat window**: The newest stretch of a conversation that a viewer has loaded. It grows backwards as the reader scrolls up; the computer keeps the whole conversation.

**Edit from here**: Going back to just before a message you sent. The message returns to the message box, and what followed leaves the chat, the agent's memory and, if you choose, the files. It can be undone until something new is sent.
_Avoid_: Rewind (in the product), revert, checkpoint

**Step summary**: A finished tool call reduced to what names it (its kind, its subject, its line counts). A phone loads these with a chat window and reads a step in full when it is opened.

**Resume hint**: A fingerprint of the chat window a viewer already has, so the computer sends only what is missing.

**Live progress**: What a person's running chats are doing, shown on their phones while Zuse is closed there. A computer reports its chats to the account's server, which adds cloud chats and pushes the result, the **picture**, to each phone.

**Phone widget**: A small layout an agent describes for a phone's Home Screen: text, numbers, gauges, lists and buttons, never code. The computer whose agent saved it keeps it, the chat shows it as a card, and phones copy it.

**Connection owner**: The one module that decides when a phone opens, checks and replaces its connection to a computer. Everything else only reports what happened.

**Standby socket**: A second connection a paired link opens when the current one goes quiet, so the session can move over without waiting for a timeout.

**Computer connection**: Everything a phone holds for one computer: its connection, its live lists and how it is doing. Each saved computer has one, side by side.

**Focus**: The computer connection the open conversation uses. Opening a conversation on another computer moves it there.

**Provider**: A company whose machines run cloud computers (Boxd, Boat, E2B, Daytona, Prized). Each has a stable id such as `boxd`, stored on every cloud computer.

**Provider adapter**: The code that drives one provider's machines through the shared provider interface (create, sleep, wake, delete, run commands). Nothing outside it talks to the provider directly.

**Manifest**: The static description each provider adapter publishes: what a connection needs, where the runtime lives on its machines, how it sleeps and starts, and which worker paths it takes part in. Code asks the manifest instead of comparing provider ids.

**Plugin**: One provider's constructor: it turns a validated connection config into a live provider adapter, and into that provider's own image builder and project preparation where its manifest says it has them.

**Managed connection**: Our own account with a provider, configured from worker settings. A cloud computer that names no connection runs here.

**Provider connection**: An account's own provider account and API key, stored sealed and verified by the worker. A cloud computer may name one; the controller does not yet create or delete computers on it.

**Controller path**: How the provider controller treats a cloud computer: on a managed connection, on a provider connection, or legacy (not on the controller at all). Decided from the cloud computer's provider and settings alone.

**Resolver**: The one module that decides a cloud computer's controller path and finds the provider adapter for it (managed or the account's own connection), and lists the adapters the worker's sweeps visit.

**Computer surface**: Another computer's chat as the main pane shows it: its conversation, tabs and side panels, built on that computer's engine, beneath this window's own sidebar and controls.

**Chat reference**: A chat id together with the key of the computer it belongs to. Saved without a computer, it means this computer. A key the computer is also known by (an alias) still finds it.

**Route**: One way to reach a computer: a paired link (its address plus the local network and tailnet addresses it carries) or the account route, granted through this computer's engine. A computer has one identity and an ordered list of routes, paired links first and the account route last. Its connection owner uses the first route that answers as that computer and moves back to a higher route when it answers again. A route is never a computer of its own.

**Alias**: Another key a computer is known by: the key of a saved entry or connection that turned out to be the same computer, or a route's own key. Chats, tabs and caches saved under an alias still reach the computer.

**Settings scope**: The computer whose settings the Settings pages that live on a computer show and edit, chosen with "Settings for". "All computers" edits every connected computer at once and shows "Mixed" where their values differ.

**Run on**: The composer's choice of computer for a new chat. It defaults to the computer last used for the project and never swaps an offline one for another silently.

**Offer**: What one payer makes available for one agent in a workspace: a member's connection (or a shared one) with that agent's models, or the workspace's Zuse credits with the credit models. An agent the member has not connected there is listed as needing a connection. New and existing cloud chats see the same offers.

**Launch choice**: The agent, model, reasoning and payer of a cloud chat, decided once from the offers, sealed by the server and read as given by the cloud computer. Credits are only chosen for a credit model the member picked.

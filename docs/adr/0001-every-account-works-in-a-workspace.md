---
status: accepted
---

# Every account works inside a workspace

Ownership used to be split between an account's "Personal" space and organization workspaces. On the server, every owned row stored one of four owner formats, and `Scope::Personal` skipped membership checks. On the desktop, Personal meant "no workspace selected" and lived in a different folder depending on how Zuse was started. Those special cases kept breaking: Personal disappearing from the switcher, a sync prompt that stopped the engine, and placeholder `dev-org/dev-user` folders in release builds.

We decided there is one kind of workspace:
- Every account always has a selected workspace. The first one is named during onboarding, and anyone can be invited into any workspace at any time.
- Chats, projects, plugins, GitHub repositories, cloud computers, the plan and settings belong to a workspace. Switching workspaces switches all of them.
- AI subscriptions used by cloud computers are member connections: connected per member, per workspace. Workspace API keys and plugins can be shared with every member.
- Local agent logins stay with the computer and do not change when switching workspaces. Scoping them per account broke people's existing CLI logins, and that work was reverted (#778).
- Local use is free. A plan only unlocks cloud computers, so neither onboarding nor local chats wait for payment.

## Considered options

- **Keep Personal as a virtual workspace keyed by the account.** It would need no data migration, but inviting someone into it would still need a conversion, and the server would keep a second authorization path forever.
- **Re-key every existing Personal owner at once.** It would be simplest afterwards, but it is a single irreversible step across about ten tables and the billing customer.
- **Chosen:**
  1. New accounts get an organization-backed workspace straight away.
  2. Existing Personal owners are migrated account by account. The migration reuses the billing cutover, which re-keys an owner while keeping its payment customer.
  3. The legacy owner is read through a single `WorkspaceId` mapping until the migration finishes. Then `Scope::Personal` is deleted.

## Consequences

- Personal plugins no longer appear in another workspace's chats. Members add a plugin to a workspace explicitly.
- A member's cloud subscription has to be connected again in each workspace that uses it.
- Moving desktop data into per-workspace folders happens once and never deletes anything. It leaves a pointer at each old path so the move can be undone.
- Enrolled cloud computers retain their existing database paths because those paths are part of the storage identity and signed recovery grants. Changing the profile API does not move that data; a path change requires a verified storage-format migration.

# Cloud Provider Plugins

Goal: adding a cloud provider means writing one adapter and nothing else, and any account can run its cloud computers on its own provider account with its own API key ("bring your own cloud").

Today the `Provider` trait (`crates/cloud/src/providers/contract.rs`) is already a clean seam, but about 180 places outside the adapters still name a provider: `ProviderId` is a closed enum, keys come from worker environment variables, and images, machine layout, first start, memory sleep and billing branch on `== ProviderId::Boat` / `provider = 'boxd'`. Every new provider also needs a migration that rewrites six `CHECK (provider IN (...))` constraints (see `0033_prized_provider.sql`).

## Performance

Adapters sit on the control plane only: create, sleep, wake, delete, image builds, the keep-running pass and reconciliation. Chat, terminal and file traffic go from the runtime to the API over its own connection and never touch an adapter. Adapters are already called through `Arc<dyn Provider>`, so a plugin costs one virtual call per lifecycle step. Per-account connections are opened once and cached by `(connection id, epoch)`, so sealed keys are not decrypted per call.

## Design

### 1. Manifest: an adapter describes itself

Each adapter exports a static `ProviderManifest`. Code outside the adapter asks the manifest instead of comparing provider ids. The manifest is the only statement of a capability: the `Provider` trait keeps effect methods (`keep_running`, `apply_size`, `sleep_memory`, `verify_artifact`) but no capability queries; callers ask the manifest whether a capability applies.

| Field | Replaces |
|---|---|
| `id` (slug), `label` | `ProviderId::as_str`, display names |
| `config` fields (`api_key` secret, `region`, `organization`, `base_url`, …) | `api_key_env` plus the per-provider env reads in `registry.rs` |
| `layout`: `Root` or `Home { dir }` | `Layout::for_provider` and the hardcoded home paths (layout paths derive from `dir`) |
| `sleep`: `HibernateDisk`, `PauseMemory`, `Stop` | comments and checks on what `sleep` means |
| `memory_sleep: bool` | `provider == boxd \|\| provider == e2b` (lifecycle, worker, authority connection, managed bases) |
| `first_start`: `SnapshotResume` or `GuestStart` | `guest_start()`, retained resume, Boat-only bootstrap |
| `artifact_binding: Required { name_prefix } \| Forbidden` | E2B binding checks in managed bases and caches, and the binding name rule |
| `images`: `Snapshot`, `Template`, `PausedFork` or `None` | `user_images::PROVIDERS`, `home_base()` |
| `project_preparation` | the Boxd-only project preparation setup |
| `running_limit`, `applies_size`, `lists_machines`, `usage_report` | `has_running_limit()`, `applies_size()` and the `Ok(None)` defaults |

### 2. Plugin: one constructor per adapter

```rust
pub trait ProviderPlugin: Sync {
    fn manifest(&self) -> &'static ProviderManifest;
    fn connect(&self, config: &ProviderConfig) -> Result<Arc<dyn Provider>, ProviderError>;
    fn user_images(&self, config: &ProviderConfig)
        -> Result<Option<Arc<dyn UserImageBackend>>, ProviderError>;
    fn project_preparation(&self, config: &ProviderConfig, context: &PreparationContext)
        -> Result<Option<Arc<dyn PreparationBackend>>, ProviderError>;
}
pub static PLUGINS: &[&dyn ProviderPlugin] = &[&boxd::PLUGIN, &boat::PLUGIN, /* … */];
```

`ProviderConfig` is a validated map of the manifest's fields. The worker environment becomes one source of config: the *managed connection*, i.e. our own accounts. The five places that build adapters straight from env (`registry.rs`, `user_images/worker.rs`, `project_preparation.rs`, and the image and billing workers in `apps/cloud/src/main.rs`) all go through `PLUGINS`.

The provider id becomes a slug string in the database and protocol. The CHECK constraints listing provider names are dropped once and validated in Rust against `PLUGINS`, so a new provider needs no migration. Clients already treat unknown providers as hidden.

### 3. Connections: bring your own account

New table `zuse_rust_provider_connections`: `id`, `account_id`, `provider`, `label`, `sealed_config`, `epoch`, `status` (`verifying`, `ready`, `failed`, `revoked`), `verified_at`, `created_at`. The config is sealed with `seal_api("provider-connection:{account}:{id}:{epoch}", json)` like GitHub and agent credentials. It is opened only in the worker, never returned to clients, and kept out of guest environments the way `is_api_key_env` does today.

- **Connect:** the API stores the sealed config. The worker verifies it with a cheap read (inspect or list) and then prepares the base image in that account (section 4).
- **Resolve:** a workspace stores `provider` plus an optional `provider_connection_id`. `provider_for_job` becomes `Resolver::for_workspace`: no connection means the managed connection; otherwise the account's connection, cached by `(id, epoch)`. The `providerConnectionId` paths already in billing and deletion become the real thing instead of refusals.
- **Rotate or remove:** rotating bumps `epoch`. Removing is refused while computers still use the connection; the user deletes or moves them first.
- **Reconciliation** runs per connection with jitter. Ownership still comes from our machine ledger, never from a provider listing, because a user's account also holds machines we didn't make.

### 4. Images in someone else's account

Our managed bases are snapshots inside our own provider accounts and can't be shared into a user's account. Each connection therefore gets its own base, built in that account after it connects, using the provider's image strategy and the same pinned base recipe and runtime install. It rebuilds automatically on each new base release, like per-account images do now. The settings card shows "Preparing your cloud" (about 5 to 10 minutes) until it is ready.

The plugin hands back its own deep `UserImageBackend` (`ProviderPlugin::user_images`, `Some` exactly where the manifest's `images` is not `None`), and likewise its `PreparationBackend` for project caches where the manifest sets `project_preparation`. The image worker and project preparation iterate `PLUGINS` with each connection's config and key what they get by provider; they never name an adapter.

There is no shared create/step/save/delete `ImageBackend`. The strategies differ in more than their calls: a Snapshot image is a saved disk of a builder that is then deleted, while a PausedFork image *is* the paused builder, which must never be sent a command and whose lifetime is the image's. A shared step interface would either leak those rules to every caller or be so thin that each provider re-implements the phases behind it. Keeping the whole build behind `UserImageBackend` (base version, step, builder guest) keeps that knowledge in one place per provider. The per-provider host traits (`ImageHost`, `BoatImageHost`, `SandboxHost`) are internal seams of each builder, private to its image module; the Boxd and Boat builders' own tests drive them with fakes.

### 5. Cloud integrations catalog

Zuse hosts the backend, workers, provider adapters and relay. The user supplies a provider token, not a server, driver package or endpoint. The same adapter runs for managed and user connections; only the credential source and account-scoped resources differ. A provider need not have managed credentials to offer a user connection.

Settings → Cloud shows available integrations and connected accounts. Populate cards and setup fields from public metadata for eligible server plugins in `PLUGINS`, not a client allow-list. Never expose worker environment settings or credentials.

1. Click **Add** on a provider card and enter the API token. Ask for other account settings only if required. Explain provider charges before starting any billable preparation.
2. Adding an integration creates an account-scoped provider connection through the existing API, not a separate software installation. Show **Verifying** → **Preparing your cloud** → **Ready**, or an actionable failure. Verification alone must not unlock creation.
3. Choose a ready connection for a new computer. Use its ID, not just the provider slug, for machine and image operations. Never fall back to managed keys.
4. Allow token rotation and removal from the connected account card. Refuse removal while computers depend on it.

### 6. Billing

Machines on a user's own connection are not charged machine-minutes: the user pays their provider. Bring-your-own-cloud is a flat plan for the control plane, storage and relay. If the adapter has a usage report, Usage shows the user's own provider spend next to their computers.

## Phases

Keep changes behind the connections flag until the driver and product launch checks pass.

1. **Manifests.** Add `ProviderManifest` to each adapter and replace the provider-equality checks in layout, first start, memory sleep, artifact binding and image provider lists with manifest queries. No behavior change; existing tests stay green.
2. **Plugins and slugs.** `ProviderPlugin::connect` for every adapter, `PLUGINS` replaces the registry match and the four other env constructors, and one migration drops the provider-name CHECKs.
3. **Connections.** Table, sealing, connect/verify/remove API, `Resolver::for_workspace`, per-connection reconciliation.
4. **Images.** Plugins hand back their own image builders; per-connection base builds.
5. **Integration catalog.** Expose eligible hosted adapters and their setup forms. Test adding a connection without any managed key for that provider.
6. **Product.** Settings → Cloud → Your cloud accounts; choosing a connection for a new computer; the plan and billing changes.

## Rollout decisions (not launch status)

- Bring your own cloud first. No preferred provider. Users add a hosted integration with their own provider token. The standalone plan is $10/month for control plane, storage and relay. The provider bills compute directly; no managed machine-minute charges.
- Managed choice follows. Show the selected provider's rate before creation. Keep the existing managed default until rollout.
- Selection and default changes apply only to new computers. Existing computers stay on their original provider and connection. Handoff is required, but cross-provider moves are not supported.
- Require create, sleep, wake, delete and handoff; memory sleep and project caches only where the manifest supports them.

### Before enabling BYO creation

Keep allocation blocked until in-place runtime and CLI updates work, the connection has a verified base for the current release, and the worker can reconcile and clean up every machine it creates. Verification alone is not launch readiness. Test key revocation, quota exhaustion, region mismatch and rollback with live machines. Stop new placements before draining workers; disabling connections must never redirect a machine to managed credentials.
